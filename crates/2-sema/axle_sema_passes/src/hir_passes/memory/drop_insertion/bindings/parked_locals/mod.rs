//! The names a body hands to a second owner that outlives the call.
//!
//! A local declared from a fresh allocation, or a name bound to an `own`
//! parameter, is the caller's to release when the body only returns it. When the
//! body also parks it — stores it in a field or a global, passes it to a callee
//! that keeps it, captures it, builds a value around it — a second owner holds
//! the same block, and the caller that took the result as its sole owner
//! releases what that owner releases too.
//!
//! Entry: a function body and the callee fact "keeps its argument". Exit: the
//! locals and parameters named anywhere but as the plain operand of a `return`
//! (seen through the casts that keep the object, a nullable widening among them)
//! or a part of the struct or enum literal it hands back,
//! the base of an index, a field access or a `.length`, a base of a bulk array
//! statement (the loop it replaced indexed it), a side of a comparison (`n == null`
//! looks at the name and answers a `bool`), a `let` or a store that only renames them,
//! the operand of a `drop` (which ends the block rather than handing it
//! on, unless a rename gives the block a second name), the handle an `await` waits
//! for (it reads the result, and keeps no handle), an argument the
//! callee provably does not keep, or an argument a constructor takes when its
//! new object is stored back under the same name (`head = new Cell(t, head)`).
//!
//! A rename joins its two names to one verdict, so a buffer parked through a second
//! name is parked. A call proven to hand one of its arguments back (`a.me()`) is
//! that argument, so `let b = a.me();` is a rename too.
//!
//! A name parked on one path and returned on another is not parked: on the path that
//! returns it, nobody else ever held it. [`before_return`] keeps the names parked at
//! a point a `return` of them can still follow.
//!
//! Which way it errs: every shape not listed counts as parking, which withholds
//! the caller's release of the result — a leak, never a double free. A value read
//! out of a name by index or field is not the name, so parking that value does
//! not park the name.

mod before_return;
mod renames;
mod scan;

#[cfg(test)]
mod before_return_tests;
#[cfg(test)]
mod tests;

use std::collections::HashSet;

use axle_hir_core::ids::{LocalId, ParamId};

use axle_hir::expr::{Binding, HirCallTarget};
use axle_hir::stmt::HirBlock;

use axle_sema_facts::ownership::retention::OwnershipFacts;

use scan::{ArgumentFacts, Scan};

/// Whether the callee keeps the argument at a position past the call.
pub(in super::super) type RetainsArgument<'a> = &'a dyn Fn(&HirCallTarget, usize) -> bool;

/// The locals and parameters a body parks — see the module doc.
pub(in super::super) struct ParkedLocals {
    names: HashSet<Binding>,
}

impl ParkedLocals {
    /// The names `body` parks, asking `retains` about every argument that is a
    /// bare name and `facts` what each constructor does with its arguments.
    ///
    /// A body whose paths cannot be followed has every name it parks counted.
    pub(in super::super) fn of(
        body: &HirBlock,
        facts: &OwnershipFacts,
        retains: RetainsArgument<'_>,
    ) -> Self {
        let arguments = ArgumentFacts { facts, retains };
        let scan = Scan::of_body(body, arguments);
        let before_a_return = before_return::parked_before_a_return(body, arguments, &scan);

        let mut names = before_a_return.unwrap_or_else(|| scan.parked.clone());
        names.extend(scan.sole_names_with_another());
        scan.renames.join(&mut names);
        ParkedLocals { names }
    }

    /// Whether the body parks `local`.
    pub(in super::super) fn contains(&self, local: LocalId) -> bool {
        self.names.contains(&Binding::Local(local))
    }

    /// Whether the body parks `param`.
    pub(in super::super) fn contains_param(&self, param: ParamId) -> bool {
        self.names.contains(&Binding::Param(param))
    }
}
