//! Moving a hot loop out of a larger function, so the loop alone takes the
//! `x86-64-v3` copy.
//!
//! A hot loop is one the vectoriser rewrites on float lanes at the copy's level
//! (an integer loop gains only the width, not worth a second body), one that
//! already holds wide work (an `fma`, a vector of 256 bits or more), or one that
//! calls on every iteration a function a switch enters, whatever
//! its form: `for … of`, `while`, `do … while` or C-style `for`. It moves into
//! `<name>$loop<k>`, which the selection that follows copies, when copying
//! its function whole would cost more or cannot be done:
//!
//! | The function | Its hot loops |
//! |---|---|
//! | copyable, and little more than its loops | stay: the whole function is copied |
//! | copyable, with enough besides them (`limits::SIMD_LOOP_OUTLINE_MIN_SURROUNDING_STMTS`) | move: `main` is not doubled for one loop |
//! | not copyable (it may throw, uses the arena, owns a parameter, is a constructor…) | move: the loop is the only part that can reach v3 |
//!
//! What the loop touches is asked of `outlining::scan`, the classifier
//! `branch_outline` reads too, and its captures cross the call by
//! `outlining::capture`'s table, under the loop's own admission rule:
//!
//! | The loop… | Becomes |
//! |---|---|
//! | reads the receiver of a method whose receiver is a pointer | the receiver, first, under the caller's `self_abi` |
//! | reads an outer local or parameter that owns nothing, or an outer local `T[]` | a borrowed parameter |
//! | writes through an outer local `T[]` (`d[i] = x`, or a bulk fill or copy into it) | a `mut` parameter: a `T[]` is a pointer, so the write lands in the caller's array |
//! | assigns one outer scalar whole (`acc = acc + x`) | a parameter carrying the value in, and the result carrying it out: `acc = f$loop0(…, acc)` |
//! | reads an outer vector wider than 128 bits, an immutable `let` of a pure constructor (`splat`, the literal list) over bindings that never change | no capture: the `let` is copied ahead of the loop in the new function, its operands captured like any other read |
//!
//! What the caller knows of an argument crosses the call as a fact on the new
//! function, which has no other caller: the element count of a `T[]` argument
//! (`HirFunction::entry_buffer_counts`), and the literal a carried counter was
//! declared with when that `let` is the statement just before the loop.
//!
//! A vector wider than 128 bits cannot cross the call by value, since the two
//! levels pass it in different registers, so a copy is the only way such a read
//! moves. Anything else leaves the function as it is: a second outer local
//! assigned whole, an outer write the call could not carry back (a fixed `T[N]`
//! is passed by value, a value receiver is copied, a parameter is the caller's),
//! a wide vector that is not such a `let` (a parameter, a load, a call, a
//! mutable operand), a loop whose anchor names two loops, and whatever the scan
//! refuses (a `return` or `throw` out of the loop, an `await`, a closure…).
//!
//! | File | Holds |
//! |---|---|
//! | `pass.rs` | the pass over the program |
//! | `select.rs` | which loops are hot, found and taken again by their anchor, and the "little more than its loops" rule |
//! | `plan.rs` | the admission of one loop and the signature its captures give |
//! | `stays.rs` | the premise a loop broke, named by binding |
//! | `journal.rs` | the journal line of each hot loop: moved, or kept and why |
//! | `remat.rs` | which wide vector definitions a loop may recompute in its new function |
//! | `apply.rs` | the move itself: the new function, the call left in place |
//!
//! Entry: post-check, before `auto_vectorize`, so the loop moves as written
//! and the rewrite finds it in its new function. Exit: the caller holds a call
//! where the loop was; the locals the loop declares move with it under their
//! ids, and every node keeps its id (nodes move, none is copied). A copied
//! `let` is the exception: the caller keeps its own, the new function gets a
//! clone under the same local id and fresh node ids.

mod apply;
mod journal;
mod pass;
mod plan;
mod remat;
mod select;
mod stays;

pub(super) use pass::outline_hot_loops;
pub(super) use select::{leaves_enough_around, outermost_loop_sizes, statements_in, HotLoops};
