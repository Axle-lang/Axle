//! Who owns a value, who keeps it, and who is allowed to release it.
//!
//! The densest group here, and the one where a second opinion is most
//! expensive: every fact below gates the insertion or the omission of a
//! release, so two passes disagreeing is a double free or a leak rather than a
//! missed optimisation.
//!
//! - [`retention`] — [`retention::OwnershipFacts`]: the call-target →
//!   `FunctionId` resolver and the per-parameter `own` table, built once from
//!   the program. It answers what a callee does with an argument: retains it,
//!   moves it into a container, releases it.
//! - [`param`] — what a callee does with a parameter, derived from its *body*
//!   rather than from its declaration. [`param::store_away`] is read by
//!   [`retention`] **before** the declared convention, because `own` is the
//!   right to release and not a statement about what happens to the value: a
//!   borrowed parameter written into a field is retained in fact while
//!   declaring that it is not. [`param::capture`] is the one escape / capture
//!   walk, read by the refcount convention and the ABI-attribute stamp.
//! - [`released_elsewhere`] — the locals a body releases somewhere other than
//!   their scope exit (a deferred `drop`, an `own ↔ Shared` transition, a raw
//!   index read), in one walk.
//! - [`escape`] — which store targets place a value where it can outlive the
//!   frame, and which sub-expressions a control-flow form yields as its value.
//! - [`literal_block`] — the block an array literal of pointers lowers to, and
//!   the initialiser its tail yields, so a reader can tell storage obtained
//!   right there from a name that merely points at some.
//! - [`huge_tier`] — the one statement of when an array allocation reaches the
//!   huge (mmap) tier, read by the tier router and by the local reclaim so the
//!   buffer's release always matches its allocator.
//! - [`index_only`] — the locals a body only indexes or measures, so a buffer
//!   bound to one can live in its frame and its release is withheld by the same
//!   answer that placed it there.
//! - [`rc`] — a strong-refcount binding's co-ownership state, so the
//!   `RefcountInc` and the scope-exit `RefcountDec` are decided by one verdict.
//!   A dec without its inc is a premature free, not a leak.
//! - [`clean_move_ins`] and [`sole_use_params`] — the temps and the parameters a
//!   body may move into a place that takes them over, so a value one reclaim reads
//!   as moved and another as live cannot be released twice.
//! - [`provenance`] — where the storage a value names came from, given what the
//!   reader's body knows: the one walk every claim of ownership starts from.
//! - [`strings`] — the owned-`String` producer predicate.
//!
//! # Which way it errs
//!
//! It inverts between the modules here, so each states its own.
//!
//! The rule of thumb: answering "yes, it is retained / it escapes / it is
//! co-owned" declines a release, which costs a leak; answering "no" performs
//! one, which is a double free landing in a caller on a line that did nothing
//! wrong. The two are not symmetric, so anything unrecognised widens the
//! retained set.

pub mod huge_tier;
mod locals;
pub mod param;
pub mod provenance;
pub mod retention;
mod values;

pub use locals::{clean_move_ins, index_only, released_elsewhere, sole_use_params};

pub use values::{escape, literal_block, rc, strings};
