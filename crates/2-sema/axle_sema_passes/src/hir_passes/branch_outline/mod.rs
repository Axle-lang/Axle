//! Keep a small function small: move its heavy branch into a function of its
//! own, so the part every caller runs folds into them and the part few reach is
//! paid for once.
//!
//! A growth path is the pattern — `if (fits) { return; }` then an allocation
//! and a copy loop. Folded whole, every call site carries the loop and the
//! `malloc`; split, it carries the test and a call, and the heavy half lives in
//! `<name>$tail`, which `inline_decision` keeps out of line
//! (`HirFunction::split_from`). No cold/hot guess is made: a region leaves only
//! when it allocates, next to which a call costs nothing.
//!
//! **Entry**: post-check, after `dce` — ownership, `drop_insertion` and every
//! verifier have run, so a region's cleanups are already inside it and nothing
//! downstream re-plans them. **Exit**: every split function is unchanged in
//! behaviour; `region` holds the admission rules and `extract` the move.
//!
//! Candidates are the bodies an inline tier may fold into every caller — one
//! `InlineRequest::folds_into_every_caller` admits (`@inline(always)` or the
//! compiler's own demand), or no larger than the inline *hint* threshold — minus
//! the shapes whose frame a call cannot reproduce: native, machine, arena-scoped,
//! templated or carried bodies, and a body that may throw. `is_candidate`
//! carries why the gate reads the body's own count at that threshold rather than
//! `inline_decision`'s expanded one. The template, arena and may-throw verdicts
//! it reads are recomputed on entry, since their official stamps come later.

mod extract;
mod pass;
mod region;

pub(crate) use pass::run;

#[cfg(test)]
mod tests;
