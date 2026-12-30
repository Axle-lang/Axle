//! The locals a drop flag can serve, read off the untouched body.
//!
//! A flag records at run time that a local left through a door
//! (`bindings::departure_doors`), so the scope-exit release of the local can run
//! on the paths that did not hand it on.
//! That only holds for a local whose every departure and every store the walk
//! can see, so the answer is a conjunction of facts about the whole body:
//!
//! * the name leaves **only** through doors the walk marks, in code it reads in
//!   place (`MovedLocals::flaggable`), so the walk marks each departure: ahead of
//!   an expression statement or a block's tail for a door on its spine, at the
//!   operand itself for any other (`bindings::flag_in_place`);
//! * the binding is a `let` in a block, whose initialiser delivers storage this
//!   body solely owns — a fresh allocation, a call whose callee provably
//!   hands its result over (`CalleeReturns::hands_over`), or the storage an
//!   `own` parameter transferred, bound before the plan
//!   (`bindings::own_param_binding`): the storage the flagged release will free;
//! * some departure sits in a different block than the declaration, or follows
//!   a `return`, `throw`, `break` or `continue` written earlier (`early_exits`),
//!   so the move is conditional. A move on every path of the declaring block
//!   needs no flag: `bindings::hand_release` answers it. A store that gives the
//!   name storage of another owner (`x = param;`) makes it conditional just the
//!   same: the exit frees what the name holds on the other paths only;
//! * every store into the name is a statement of its own or a block's tail,
//!   where the walk can order the release of the displaced value around it, and
//!   no store copies the value of another name into it or out of it;
//! * no store displaces a value a choice may have named, `let b = c ? a : d; a = d;`:
//!   `b` belongs to neither set, and would read what the store released;
//! * a statement that moves and stores the name (`b = grow(b);`) stores owned storage;
//! * a `drop` of any member is a departure like a move, and a store after it
//!   is ordered by the flag as a store after a move is; a set a join touches
//!   is not served when dropped.
//!
//! A `let alias = owner;` names the storage a second time without a second
//! release, so the two are one `OwnerSet`: the flag of the value they share
//! (`bindings::drop_flags`) is set by the move of any member, and the set is a
//! candidate only when every departure of every member is a door the walk marks
//! and every member is stored into at most once, by a statement of the owner's
//! block. There the walk splits the value (`bindings::split_store`): the name
//! stored into starts a value of its own, and the one it leaves keeps its flag
//! for the members that still name it. A member stored into under a branch or
//! in a loop, or anywhere in a machine, parts from the value instead
//! (`parted`).
//!
//! A statement `target = source;` between two names of one block joins the
//! same way from the store on (`OwnerSet::joined`): the target owns a value
//! of its own until the store, which releases it, and names the source's value
//! afterwards. It is sound only when each name owns its storage, the target is
//! stored into once and never moved before the store, and the source is never
//! stored into: then no other name can reach the value the store displaces, and
//! the one flag of the source's set answers for the value the two names share.
//! Both sets must be served, or neither is.
//!
//! Entry: the body as the author wrote it, with the door table and the
//! flaggable set the move collector produced. Exit: the owner sets that
//! satisfy the conjunction; the walk decides at the declaration whether it can
//! keep the promise.

mod early_exits;
mod joins;
mod parted;
mod scan;
#[cfg(test)]
mod tests;

pub(in crate::hir_passes::memory::drop_insertion) use scan::{
    flag_candidates, Departures, FlagRefusal, RefusedSet,
};
