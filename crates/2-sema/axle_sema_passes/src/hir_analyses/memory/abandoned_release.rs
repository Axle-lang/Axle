//! Stamp, on every allocation's unwind edge, what it releases of the block a
//! raising constructor abandons ([`axle_hir_core::verdict::AbandonedBlockRelease`]).
//!
//! The verdict joins two facts sema already holds: the storage tier the node's
//! variant pins, and the constructor's `HirFunction::unwind_owner`. Only a
//! constructor whose raising paths leave the block to the allocation
//! (`UnwindOwner::Allocation`) lets the tier's release run; a declared leak, an
//! unstamped constructor and a site whose constructor is not called here leave
//! it withheld. The plain `new` lowering and the `spawn new` thunk read this one
//! answer, so the two doors cannot disagree on whether a block is freed.
//!
//! An analysis because `unwind_owner` is concluded inside `drop_insertion`, and
//! every transform that clones or rebuilds an allocation node runs before this
//! table. Overwritten unconditionally, so a clone carries no stale verdict.
//!
//! Entry: `unwind_owner` stamped on every constructor, `ctor_fid` settled on
//! every site. Exit: every allocation's edge carries its release; the default,
//! `Withheld`, leaks the block on the throwing path and never frees storage the
//! constructor may have parked.

use std::collections::HashSet;

use axle_hir_core::ids::FunctionId;
use axle_hir_core::verdict::{AbandonedBlockRelease, CtorDisposition, UnwindOwner};

use axle_hir::expr::HirExpr;
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

/// Stamp the abandoned-block release on every allocation of every body.
pub(crate) fn run(program: &mut HirProgram) {
    let owners = BlockOwningConstructors::of(program);
    let mut stamper = ReleaseStamper { owners: &owners };
    for function in program.functions.iter_mut() {
        stamper.visit_block(&mut function.body);
    }
}

/// The constructors whose raising paths leave the abandoned block to the
/// allocation that obtained it.
struct BlockOwningConstructors {
    ids: HashSet<FunctionId>,
}

impl BlockOwningConstructors {
    fn of(program: &HirProgram) -> Self {
        let ids = program
            .functions
            .iter()
            .filter(|f| matches!(f.unwind_owner, Some(UnwindOwner::Allocation { .. })))
            .map(|f| f.id)
            .collect();
        Self { ids }
    }

    /// What `expr`'s edge releases, or `None` when `expr` is no allocation.
    ///
    /// The release is owed only where this site calls the constructor: a body
    /// spliced into the site raises from the site's own statements, which
    /// release what they own.
    fn release_of(&self, expr: &HirExpr) -> Option<AbandonedBlockRelease> {
        let tier = expr.alloc_tier()?;
        let invoked = expr.alloc_ctor_disposition() == Some(CtorDisposition::Invoked);
        let owned = expr
            .allocation_ctor_fid()
            .is_some_and(|ctor| self.ids.contains(&ctor));
        Some(if invoked && owned {
            tier.abandoned_block_release()
        } else {
            AbandonedBlockRelease::Withheld
        })
    }
}

/// Walks the canonical HIR, so an allocation nested in an operand, an arm or a
/// synthesised machine is reached without a hand-rolled descent.
struct ReleaseStamper<'a> {
    owners: &'a BlockOwningConstructors,
}

impl HirVisitMut for ReleaseStamper<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        let Some(release) = self.owners.release_of(expr) else {
            return;
        };
        if let Some(edge) = expr.allocation_unwind_mut() {
            edge.set_abandoned_block_release(release);
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::verdict::LeakReason;

    use axle_hir::expr::HirExprKind;
    use axle_hir::visitor::{walk_hir_expr, HirVisit};

    use crate::tests::analyze_code;

    use super::*;

    /// The release stamped on the allocation `function` makes: the fixtures'
    /// `make` allocates exactly one object.
    fn release_in(program: &HirProgram, function: &str) -> AbandonedBlockRelease {
        struct Find {
            found: Vec<AbandonedBlockRelease>,
        }
        impl HirVisit for Find {
            fn visit_expr(&mut self, expr: &HirExpr) {
                walk_hir_expr(self, expr);
                if let HirExprKind::HeapAlloc(a)
                | HirExprKind::StackAlloc(a)
                | HirExprKind::SharedAlloc(a) = &expr.kind
                {
                    self.found.push(a.unwind.replay().abandoned);
                } else if let HirExprKind::ArenaAlloc(a) = &expr.kind {
                    self.found.push(a.unwind.replay().abandoned);
                }
            }
        }
        let body = &program
            .functions
            .iter()
            .find(|f| f.name == function)
            .expect("the fixture declares the function")
            .body;
        let mut find = Find { found: Vec::new() };
        find.visit_block(body);
        assert_eq!(find.found.len(), 1, "`{function}` allocates one object");
        find.found[0]
    }

    const CONTAINED: &str = "exception Boom {
    constructor(message : string) { super(message); }
}
class Gauge {
    level : i32;
    constructor(level : i32) ! Exception {
        if (level < 0) { throw Boom(\"negative\"); }
        self.level = level;
    }
}
fn make(n : i32) : Gauge ! Exception { return new Gauge(n); }
fn main() : i32 {
    try { let g : Gauge = make(-1); return 7; } catch e : Exception { return 0; }
}
";

    /// A constructor that keeps no copy of `self` leaves its heap block to the
    /// allocation, which frees it on the raised edge.
    #[test]
    fn test_abandoned_release_contained_constructor_heap_site_frees() {
        let program = analyze_code(CONTAINED).expect("the fixture compiles");
        assert_eq!(
            release_in(&program, "make"),
            AbandonedBlockRelease::HeapFree
        );
    }

    const PARKED: &str = "exception Boom {
    constructor(message : string) { super(message); }
}
@inline(never)
fn refuse() : string ! Boom { throw Boom(\"refused\"); }
class Registry {
    pub last : Node | null;
    constructor() { self.last = null; }
}
class Node {
    pub tag : i32;
    constructor(mut reg : Registry) ! Boom {
        self.tag = 7;
        reg.last = self;
        let reason = refuse();
    }
}
fn make(reg : Registry) : Node ! Boom { return new Node(mut reg); }
fn main() : i32 {
    let reg : Registry = new Registry();
    try { let n : Node = make(reg); return 1; } catch e : Boom { return 0; }
}
";

    /// A constructor that parks `self` in an argument before it raises leaves
    /// the block to whoever holds it: freeing it would dangle the holder.
    #[test]
    fn test_abandoned_release_parked_receiver_is_withheld() {
        let program = analyze_code(PARKED).expect("the fixture compiles");
        let ctor = program
            .functions
            .iter()
            .find(|f| f.is_constructor() && f.name.contains("Node"))
            .expect("the fixture declares the constructor");
        assert!(
            matches!(
                ctor.unwind_owner,
                Some(UnwindOwner::Leaked {
                    reason: LeakReason::ReceiverParked
                })
            ),
            "the fixture must park its receiver: {:?}",
            ctor.unwind_owner
        );
        assert_eq!(
            release_in(&program, "make"),
            AbandonedBlockRelease::Withheld
        );
    }
}
