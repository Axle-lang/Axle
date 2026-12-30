//! What an exit retains: the locals a scope-exit cleanup must leave alone
//! because the value being handed out may name storage they own.
//!
//! Scope-exit cleanup must know, *before* it picks a release, which locals the
//! exit value reads — a `return`, a `throw`, a block tail. [`ExitRetention`] is
//! the one answer: it walks the handed-out expression and keeps every local it
//! reads, except where a call's result provably names none of its operands.
//!
//! Entry: three program-level tables, read-only. Exit: the set of locals the
//! exit must not release, over-approximated towards holding — a leak, never a
//! double free.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirCallExpr, HirExpr, HirExprKind, HirLValue, HirMatch};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use axle_sema_decisions::{recording, Blocker};
use axle_sema_facts::ownership::rc::branch_owns_its_count;
use axle_sema_facts::ownership::retention::{ConstructorArgument, OwnershipFacts};
use axle_sema_facts::ownership::strings::OwnedStringProducers;

use super::walker::Walker;
use crate::hir_passes::memory::drop_insertion::elements::fresh_arrays::FreshArrayProducers;
use crate::hir_passes::memory::drop_insertion::elements::owned_array_producers::OwnedArrayProducers;
use crate::hir_passes::memory::drop_insertion::ledger::release::Backed;
use crate::hir_passes::memory::drop_insertion::ledger::scope::CleanupEntry;

/// What an exit retains: the locals that must outlive the scope-exit cleanup
/// because the value being handed out may name storage they own, or because a
/// callee kept one past its return.
///
/// The difference from [`HirExpr::local_reads`] is the pruning at a call.
///
/// Every operand is kept by default, and an operand is dropped only where the
/// result cannot name what it owns — plain data, a `string` of a proven
/// producer, a scalar buffer built at the return
/// ([`ExitEscapeCollector::result_may_name_an_operand`]); on the pruned path,
/// the operands the callee keeps past its return are kept anyway, for the other
/// reason: it parked them.
///
/// The three tables are program-level and read-only: the callee conventions
/// come from [`OwnershipFacts`], and the two producer sets from the passes that
/// prove what a callee mints.
#[derive(Clone, Copy)]
pub(in super::super) struct ExitRetention<'a> {
    pub(in super::super) facts: &'a OwnershipFacts,
    pub(in super::super) strings: &'a OwnedStringProducers,
    pub(in super::super) fresh_arrays: &'a FreshArrayProducers,
    /// The callees whose returned array's live slots they proved the caller
    /// owns: a result that is one names no operand's storage.
    pub(in super::super) owned_arrays: &'a OwnedArrayProducers,
}

impl ExitRetention<'_> {
    /// The locals an exit handing out `result` must not release.
    pub(in super::super) fn locals_kept_by(&self, result: &HirExpr) -> HashSet<LocalId> {
        let mut collector = ExitEscapeCollector {
            locals: HashSet::new(),
            retention: *self,
        };
        collector.visit_expr(result);
        collector.locals
    }

    /// `true` when `value` leaves as a copy of its own numbers: every binding it
    /// was read from may be released once it is computed.
    ///
    /// `void` is out: nothing leaves, so there is nothing to compute first.
    pub(in super::super) fn leaves_as_plain_data(&self, value: &HirExpr) -> bool {
        value.ty != HirType::Unit && self.facts.names_no_storage(&value.ty)
    }
}

impl Walker<'_> {
    /// `seed` closed over the names whose release would end what it reads: the
    /// owners its names point into (`bindings::borrow_alias`), and the holder the
    /// ledger filed for each name's storage. After `out = doc;` the release may
    /// stay with `doc`, under the flag the two names share, and an exit that hands
    /// `out` out must spare it.
    pub(in super::super) fn held_with(&self, mut seed: HashSet<LocalId>) -> HashSet<LocalId> {
        self.borrow_aliases.close(&mut seed);
        let holders: Vec<LocalId> = seed
            .iter()
            .filter_map(|name| self.releases.holder(&Backed::Local(*name)))
            .filter_map(|holder| match holder {
                Backed::Local(local) => Some(*local),
                Backed::Param(_) | Backed::Field(..) => None,
            })
            .filter(|holder| !self.release_is_a_count(*holder))
            .collect();
        seed.extend(holders);
        seed
    }

    /// The bindings an exit handing out `value` must not release: the ones the
    /// value may name storage of.
    pub(in super::super) fn kept_at_exit(&self, value: &HirExpr) -> HashSet<LocalId> {
        self.held_with(self.tables.exit_retention.locals_kept_by(value))
    }

    /// The bindings a `return` handing out `value` must not release.
    ///
    /// A strong `Shared<T>` returned through a pure projection
    /// (`HirExpr::is_counted_projection`, `return o.table`) keeps none:
    /// `refcount_balance`, which runs before this pass, already prefixed the
    /// `return` with the count the caller receives, so the object it was read
    /// out of drops only its own count here. Only a `return` is sure of that
    /// count; a block tail or a `let` is answered by [`Self::kept_at_exit`].
    /// Asked of the returned value only: `return o.table.child` hands out a
    /// pointer the shared object owns, which takes no count, and keeps `o`.
    ///
    /// A branching handle whose every arm hands over a count of its own
    /// (`branch_owns_its_count`, `return flag ? a : b` after `refcount_balance`
    /// raised each alias arm) keeps none of the names its arms read either: the
    /// value is hoisted before they are released, and holds its own count.
    pub(in super::super) fn kept_at_return(&self, value: &HirExpr) -> HashSet<LocalId> {
        let value = value.peel_transparent();
        if value.is_counted_projection() || branch_owns_its_count(value, &self.local_tys) {
            return self.held_with(HashSet::new());
        }
        self.kept_at_exit(value)
    }

    /// File each counted handle of `kept` this exit leaves for a part of its object that
    /// `value` hands out: the part took no count, and nobody gives this one back.
    pub(in super::super) fn note_counts_left(&self, value: &HirExpr, kept: &HashSet<LocalId>) {
        if !recording() || value.ty.is_counted_handle() {
            return;
        }
        let owed = self
            .exits
            .entries()
            .filter_map(CleanupEntry::released_local);
        for handle in owed.filter(|local| kept.contains(local) && self.release_is_a_count(*local)) {
            self.note_unreleased(
                handle,
                Blocker::HandedOutPartHasNoCount,
                "keeps its count, for the part of its object the exit hands out",
            );
        }
    }

    /// The bindings an exit must not release while `value` is still to be
    /// evaluated: every one it reads.
    pub(in super::super) fn read_at_exit(&self, value: &HirExpr) -> HashSet<LocalId> {
        self.held_with(value.local_reads())
    }
}

struct ExitEscapeCollector<'a> {
    locals: HashSet<LocalId>,
    retention: ExitRetention<'a>,
}

impl HirVisit for ExitEscapeCollector<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Local(id) => {
                self.locals.insert(*id);
            }
            HirExprKind::Call(call) => match self.result_may_name_an_operand(call, &expr.ty) {
                true => walk_hir_expr(self, expr),
                false => self.visit_retained_args(call),
            },

            // The result is read at the awaited type: the handle's own names no
            // storage.
            HirExprKind::Await(wait) => match wait.awaited_call() {
                Some(call) if !self.result_may_name_an_operand(call, &expr.ty) => {
                    self.visit_retained_args(call);
                }
                _ => walk_hir_expr(self, expr),
            },

            // An `ArrayConcat` (`[...a, b]` / `a + b`) allocates a fresh buffer
            // and copies each segment in — scalars by value, `Shared<U>` by a
            // per-slot `RefcountInc`, a borrowed string by pointer — so no
            // source local escapes through it. Pruning the subtree keeps every
            // source freeable (else `return a + b` leaks its buffers).
            HirExprKind::ArrayConcat { .. } => {}

            // A concatenation copies the bytes of each part into a new string. Only a
            // call inside a part can have kept what it was given.
            HirExprKind::StringConcat { parts } => {
                for part in parts.iter().filter(|part| part.contains_call()) {
                    self.visit_expr(part);
                }
            }

            // A `Weak<T>` view, or a strong handle won from one, is a counted
            // reference of its own: it takes its own count when made, so the
            // handle it was read from owes its release at this exit like any
            // other. Keeping it would leave the block's strong count one too
            // high — the object would never be destroyed.
            HirExprKind::Downgrade(_) | HirExprKind::UpgradeWeak(_) => {}

            HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::SharedAlloc(_) => {
                for arg in self.retention.facts.allocation_ctor_args(expr) {
                    if self.object_may_hold(arg) {
                        self.visit_expr(arg.value);
                    }
                }
            }
            HirExprKind::StructInit(_) | HirExprKind::EnumCtor { .. } => {
                self.visit_literal_parts(expr);
            }
            HirExprKind::Match(matched) if matched.scrutinised_local().is_some() => {
                self.visit_arm_values(matched);
            }

            // Tail `arr[i] = s` yields `s`, and walking the target's receiver
            // would suppress the array's buffer free. Gated on `string`: an
            // owning element's per-slot cleanup would free the value that just
            // escaped.
            HirExprKind::Assign(a)
                if matches!(a.target, HirLValue::Index { .. })
                    && matches!(a.value.ty, HirType::String) =>
            {
                if let HirLValue::Index { idx, .. } = &a.target {
                    self.visit_expr(idx);
                }
                self.visit_expr(&a.value);
            }
            _ => walk_hir_expr(self, expr),
        }
    }
}

impl ExitEscapeCollector<'_> {
    /// `true` when the object a constructor builds may still hold `arg`, or
    /// storage reachable from it, once the exit has run.
    ///
    /// Three grounds, any one enough: the constructor keeps the argument
    /// (`ConstructorArgument::retains`, unresolved constructors included); the
    /// argument is a function value, which a callee may store past this frame;
    /// or the argument's type can reach storage the constructor could copy a
    /// pointer out of. The last is not read off the retention fact, which
    /// follows a stored parameter and not a stored element or field of one
    /// (`self.first = nodes[0]`), so releasing `nodes` would free what the
    /// returned object points at.
    ///
    /// Only an argument that carries no pointer — a scalar, or a buffer of
    /// scalars — is let go, and then only when the constructor keeps it nowhere.
    /// Which way it errs: towards **holding**, so towards leaking.
    ///
    /// A strong `Shared<T>` handle is never held: a constructor that keeps one
    /// stores it with a count of its own, paid at its store whatever the exit,
    /// so the binding — `new Holder(n)` or a read through it,
    /// `new Keeper(o.table)` — still owes its own release. Asked of the
    /// argument itself: in `new Keeper(o.table.child)` the pointer takes no
    /// count and keeps `o` through the ordinary walk.
    fn object_may_hold(&self, arg: ConstructorArgument<'_>) -> bool {
        let ty = &arg.value.ty;
        if ty.is_strong_refcounted() {
            return false;
        }
        let carries_no_pointer = self.retention.facts.names_no_storage(ty) || ty.is_scalar_buffer();
        arg.retains() || matches!(ty, HirType::Function(_)) || !carries_no_pointer
    }

    /// What a struct literal or an enum value hands out: each value put in it that
    /// names storage. `n: s.v` puts a copy of a number in, and keeps no `s`.
    ///
    /// A strong `Shared<T>` part is let go too. `refcount_balance` raised a count
    /// for the literal, so the binding the handle was read from still owes its own:
    ///
    /// ```text
    ///  let s = share new Obj();     count 1, owed by `s`
    ///  return Pack { s: s };        count 2: the caller's literal, and `s`
    ///  └─ the exit releases `s`     count 1, owed by the caller
    /// ```
    fn visit_literal_parts(&mut self, literal: &HirExpr) {
        for part in literal.literal_parts().into_iter().flatten() {
            let is_its_own =
                part.ty.is_strong_refcounted() || self.retention.leaves_as_plain_data(part);
            if !is_its_own {
                self.visit_expr(part);
            }
        }
    }

    /// What a `match` over a local hands out: one of its arm values, and
    /// nothing of the scrutinee for having been scrutinised.
    ///
    /// The scrutinee's storage is reached only through a binder, and a binder
    /// an arm value reads is kept like any other local. Whether that binder
    /// still names the scrutinee's storage is `bindings::borrow_alias`'s
    /// relation, which every reader of this set expands through: a read-only
    /// binder brings the scrutinee back, a binder that took the payload does
    /// not. A guard is a `bool`, so it hands nothing out and is not read.
    ///
    /// Keeping the scrutinee whenever it was matched left an enum whose payload
    /// an arm had moved out unreleased at the exit, with the payloads of its
    /// other variants.
    fn visit_arm_values(&mut self, matched: &HirMatch) {
        for arm in &matched.arms {
            self.visit_expr(&arm.body);
        }
    }

    /// Visit the arguments `call`'s callee keeps past the call.
    fn visit_retained_args(&mut self, call: &HirCallExpr) {
        for (position, argument) in call.args.iter().enumerate() {
            if self.retention.facts.retains_arg(&call.target, position) {
                self.visit_expr(argument);
            }
        }
    }

    /// `true` when this call's result may name storage one of its own operands
    /// owns — the only ground on which those operands are withheld from the
    /// scope-exit release.
    ///
    /// Asked of the result, where the evidence is: a number is its bits, an
    /// `enum` without a payload and a struct of numbers are no more
    /// ([`OwnershipFacts::names_no_storage`]), and a `string` the callee is
    /// proven to mint
    /// ([`OwnedStringProducers::call_returns_owned`]) reaches none of its
    /// operands. Every other result holds them — a `string` nothing proved to
    /// mint, a `Shared<U>`, a raw pointer, an array, a struct holding any of
    /// those.
    ///
    /// A callee every return of which *is* a new buffer of scalars
    /// ([`FreshArrayProducers`]) reaches none of its operands either: the buffer
    /// holds no pointer and no name of it existed to park it in an operand.
    ///
    /// Neither verdict the callee carries answers it. Freshness says what the
    /// result *is*, never what it was built from: a minted `Wrapper` may hold
    /// its argument's buffer, and E0513 refuses returning a borrowed
    /// *parameter*, not storing a borrow of its field in a fresh object.
    ///
    /// The argument's own convention says who owns the value that was passed,
    /// never where the bytes that come back live: `fn firstOf(l :
    /// ArrayList<string>) : string { return l.get(0) ?? ""; }` hands back an
    /// element `l` still owns. Both readings freed what the caller had just
    /// been handed.
    ///
    /// Which way it errs: towards **holding**, so towards leaking. Two producer
    /// facts close the cases that are closed: a fresh scalar buffer, and a fresh
    /// array whose slots the callee proved the caller owns. A result that may be
    /// made of its operands stays held.
    fn result_may_name_an_operand(&self, call: &HirCallExpr, result: &HirType) -> bool {
        if self.retention.facts.names_no_storage(result) {
            return false;
        }
        if matches!(result, HirType::String) {
            return !self
                .retention
                .strings
                .call_returns_owned(&call.target, self.retention.facts);
        }
        let names_new_buffer = result.is_scalar_buffer()
            && self
                .retention
                .fresh_arrays
                .call_yields_fresh_array(&call.target, self.retention.facts);
        // An array of owned slots the callee built is the same answer one level
        // up: every slot is a fresh object the caller now owns, so the result
        // reaches none of its operands.
        let names_new_owned = result.is_dynamic_array()
            && self
                .retention
                .owned_arrays
                .call_returns(&call.target, self.retention.facts);
        !(names_new_buffer || names_new_owned)
    }
}

/// The exit-retention rule under the shapes that compose it.
///
/// The rule has four independent axes — the result's shape, how the callee
/// treats each operand, whether the callee is proven to mint a `string`, and
/// which of the two pruned arms is reached — and a defect on any one axis
/// shows only in a combination, not in that axis alone. These pin the combinations:
/// a call inside a call, one local reaching the exit through two operands at
/// once, a target nothing resolves, and the shapes that are pruned whole.
#[cfg(test)]
mod tests {
    use axle_common::OwnershipKind::{Borrowed, Owned};
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue};

    use crate::hir_passes::memory::drop_insertion::exit_scene::{
        CallSketch, ExitScene, ARGUMENT, CALLEE, INNER_CALLEE, SECOND_SOURCE,
    };
    use crate::hir_passes::memory::drop_insertion::test_support::local_operand;

    use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

    use axle_sema_facts::ownership::retention::OwnershipFacts;
    use axle_sema_facts::ownership::strings::OwnedStringProducers;

    use super::ExitRetention;
    use crate::hir_passes::memory::drop_insertion::elements::fresh_arrays::FreshArrayProducers;
    use crate::hir_passes::memory::drop_insertion::elements::owned_array_producers::OwnedArrayProducers;

    /// The first allocation expression met in a body.
    struct FirstAllocation {
        found: Option<HirExpr>,
    }

    impl HirVisit for FirstAllocation {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if self.found.is_none() && expr.allocation_args().is_some() {
                // An owned copy: the visitor only lends the node, and the
                // assertion reads it after the walk.
                self.found = Some(expr.clone());
                return;
            }
            walk_hir_expr(self, expr);
        }
    }

    /// Whether an exit handing out the first `new` of `make` in `source` keeps
    /// the local `local` of `make` alive, under the real front end's facts.
    fn exit_of_the_first_new_keeps(source: &str, local: &str) -> bool {
        let program = crate::tests::analyze_code_uninlined(source);
        let make = program
            .functions
            .iter()
            .find(|f| f.name == "make")
            .expect("the fixture declares make");
        let mut finder = FirstAllocation { found: None };
        walk_hir_block(&mut finder, &make.body);
        let allocation = finder.found.expect("make allocates an object");
        let id = make
            .locals
            .iter()
            .find(|l| l.name == local)
            .map(|l| l.id)
            .expect("make declares the local");
        let facts = OwnershipFacts::build(&program);
        let strings = OwnedStringProducers::build(&program);
        let fresh_arrays = FreshArrayProducers::of(&program, &facts);
        let owned_arrays = OwnedArrayProducers::default();
        let retention = ExitRetention {
            facts: &facts,
            strings: &strings,
            fresh_arrays: &fresh_arrays,
            owned_arrays: &owned_arrays,
        };
        retention.locals_kept_by(&allocation).contains(&id)
    }

    const READS_ONLY: &str = "class Tree {
    pub lo : i64[];
    Tree(bounds : i64[], count : i32) {
        self.lo = new i64[count as i64];
        for (i of 0..count) { self.lo[i] = bounds[i]; }
    }
}
fn make(n : i32) : Tree {
    var bounds : i64[] = new i64[n as i64];
    return new Tree(bounds, n);
}
";

    const STORES_ARGUMENT: &str = "class Tree {
    pub lo : i64[];
    Tree(bounds : i64[]) { self.lo = bounds; }
}
fn make(n : i32) : Tree {
    var bounds : i64[] = new i64[n as i64];
    return new Tree(bounds);
}
";

    const TAKES_ARGUMENT: &str = "class Tree {
    pub n : i64;
    Tree(own bounds : i64[]) { self.n = bounds.length; }
}
fn make(n : i32) : Tree {
    var bounds : i64[] = new i64[n as i64];
    return new Tree(own bounds);
}
";

    const STORES_AN_ELEMENT: &str = "class Node {
    pub v : i64;
    Node(v : i64) { self.v = v; }
}
class Holder {
    pub first : Node;
    Holder(nodes : Node[]) { self.first = nodes[0]; }
}
fn build() : Node[] {
    var made : Node[] = new Node[2];
    made[0] = new Node(5);
    return made;
}
fn make() : Holder {
    var nodes : Node[] = build();
    return new Holder(nodes);
}
";

    /// A constructor that only reads a scalar buffer leaves it to the exit's
    /// release.
    #[test]
    fn test_exit_retention_a_read_only_constructor_argument_is_released() {
        assert!(!exit_of_the_first_new_keeps(READS_ONLY, "bounds"));
    }

    /// A constructor that stores the buffer keeps it.
    #[test]
    fn test_exit_retention_a_stored_constructor_argument_is_kept() {
        assert!(exit_of_the_first_new_keeps(STORES_ARGUMENT, "bounds"));
    }

    /// An `own` parameter is kept even when the body only reads it.
    #[test]
    fn test_exit_retention_an_own_constructor_argument_is_kept() {
        assert!(exit_of_the_first_new_keeps(TAKES_ARGUMENT, "bounds"));
    }

    /// A constructor copying a pointer out of an array of objects names storage
    /// the array owns, so the array is kept whatever the retention fact says.
    #[test]
    fn test_exit_retention_a_constructor_storing_an_element_keeps_the_array() {
        assert!(exit_of_the_first_new_keeps(STORES_AN_ELEMENT, "nodes"));
    }

    /// `return f(buf)` where the result is storage the caller comes to own:
    /// `buf` is held, whatever `f` proves about the result's identity. Nothing
    /// here says what is *reachable from* that result, and a fresh object with a
    /// field pointing into `buf` is the counterexample.
    #[test]
    fn test_exit_retention_keeps_a_borrowed_arg_of_an_in_domain_call() {
        let scene = ExitScene::new().with_callee(&[Borrowed]);
        let call = CallSketch::function(CALLEE)
            .on(local_operand(ARGUMENT))
            .returning_a_buffer();
        assert!(scene.keeps(&call, ARGUMENT));
    }

    /// An `own` argument outlives the call whatever the result is: the callee
    /// took ownership of it, so the exit must not release it.
    #[test]
    fn test_exit_retention_keeps_own_arg_a_proven_callee_parks() {
        let scene = ExitScene::new().with_callee(&[Owned]);
        let call = CallSketch::function(CALLEE)
            .on(local_operand(ARGUMENT))
            .returning_a_buffer();
        assert!(scene.keeps(&call, ARGUMENT));
    }

    /// A borrowed argument of a `string`-returning callee nothing proves mints
    /// is held: the result may be bytes the argument itself owns, and the
    /// argument's convention says who owns the value that was passed, never
    /// where the bytes that come back live.
    #[test]
    fn test_exit_retention_holds_a_borrowed_arg_of_an_unproven_string_callee() {
        let scene = ExitScene::new().with_callee(&[Borrowed]);
        let call = CallSketch::function(CALLEE)
            .on(local_operand(ARGUMENT))
            .returning(HirType::String);
        assert!(
            scene.keeps(&call, ARGUMENT),
            "nothing proved the callee minted that buffer, so the argument may own it"
        );
    }

    /// …and is pruned when the callee *is* proven to mint: a fresh buffer holds
    /// none of its operands, which is the whole reason the producer fact is
    /// consulted here rather than every `string` call holding its operands
    /// alive.
    #[test]
    fn test_exit_retention_prunes_a_borrowed_arg_of_a_proven_string_producer() {
        let scene = ExitScene::new()
            .with_callee(&[Borrowed])
            .with_string_producer();
        let call = CallSketch::function(CALLEE)
            .on(local_operand(ARGUMENT))
            .returning(HirType::String);
        assert!(scene.releases(&call, ARGUMENT));
    }

    /// `return buf` — the local IS the value, never freeable.
    #[test]
    fn test_exit_retention_keeps_directly_returned_local() {
        let scene = ExitScene::new();
        assert!(scene.keeps(&local_operand(ARGUMENT), ARGUMENT));
    }

    /// `outer(inner(h))` — the shape that shows why a verdict cannot license
    /// the pruning. Both results are storage the caller comes to own, so both
    /// operands are held:
    ///
    ///     fn inner(h : Holder) : Wrapper { return new Wrapper(h.buf); }
    ///     fn outer(x : Wrapper) : i8[]    { return x.w; }
    ///
    /// `inner` mints its result — the `Wrapper` is fresh and is not `h` — and
    /// its field is `h`'s buffer all the same. Pruning `h` because the result
    /// is fresh released the buffer the caller was handed; the program read
    /// the second call's bytes out of the first call's value.
    #[test]
    fn test_exit_retention_a_fresh_result_does_not_license_pruning_its_sources() {
        let scene = ExitScene::new()
            .with_callee(&[Borrowed])
            .with_callee(&[Borrowed]);
        let inner = CallSketch::function(INNER_CALLEE)
            .on(local_operand(ARGUMENT))
            .returning_a_buffer();
        let outer = CallSketch::function(CALLEE).on(inner).returning_a_buffer();
        assert_eq!(scene.retained_by(&outer), vec![ARGUMENT]);
    }

    /// The same nesting the other way round: the OUTER callee proves nothing,
    /// so its result may be a field of its argument — which is the inner
    /// call's result, which may in turn be the storage `h` owns. Both are
    /// held.
    #[test]
    fn test_exit_retention_unproven_outer_call_keeps_everything_below_it() {
        let scene = ExitScene::new()
            .with_callee(&[Borrowed])
            .with_callee(&[Borrowed]);
        let inner = CallSketch::function(INNER_CALLEE)
            .on(local_operand(ARGUMENT))
            .returning_a_buffer();
        let outer = CallSketch::function(CALLEE).on(inner).returning_a_buffer();
        assert!(scene.keeps(&outer, ARGUMENT));
    }

    /// One local reaching the exit through two operands of one proven call:
    /// borrowed in the first slot, `own` in the second. The `own` slot keeps
    /// it — a callee that takes ownership outlives the call whatever it
    /// returns — and the pruning of the first slot must not hide that.
    #[test]
    fn test_exit_retention_a_slot_that_keeps_is_not_hidden_by_a_slot_that_prunes() {
        let scene = ExitScene::new().with_callee(&[Borrowed, Owned]);
        let call = CallSketch::function(CALLEE)
            .on(local_operand(ARGUMENT))
            .on(local_operand(ARGUMENT))
            .returning_a_buffer();
        assert_eq!(scene.retained_by(&call), vec![ARGUMENT]);
    }

    /// A target with no static parameter list — a trait method here, a
    /// constructor or a builtin equally — resolves to no verdict and no
    /// convention. Every operand is held: the conservative answer is the only
    /// one available, and it is a leak rather than a release too many.
    #[test]
    fn test_exit_retention_an_unresolvable_target_keeps_every_operand() {
        let scene = ExitScene::new().with_callee(&[Borrowed]);
        let call = CallSketch::unresolvable()
            .on(local_operand(ARGUMENT))
            .returning_a_buffer();
        assert!(scene.keeps(&call, ARGUMENT));
    }

    /// No target kind is privileged: a method with an in-domain result holds its
    /// receiver exactly as a free function holds its parameter, whatever the
    /// verdict says the result is. `sock.getInputStream()` yields a fresh
    /// stream that is not the socket and stops working the moment the socket
    /// closes — the verdict speaks to identity, never to survival.
    #[test]
    fn test_exit_retention_an_in_domain_result_holds_a_methods_receiver() {
        let scene = ExitScene::new()
            .with_callee(&[Borrowed])
            .with_method_resolving_to_the_callee();
        let call = CallSketch::method()
            .on(local_operand(ARGUMENT))
            .returning_a_buffer();
        assert!(scene.keeps(&call, ARGUMENT));
    }

    /// `return downgrade s` hands out a weak view that counts for itself, so `s`
    /// stays releasable: kept, the block's strong count never reaches zero and
    /// the object outlives its last owner.
    #[test]
    fn test_exit_retention_weak_views_do_not_keep_the_handle_they_were_made_from() {
        let scene = ExitScene::new();
        for build in [HirExprKind::Downgrade, HirExprKind::UpgradeWeak] {
            let view = HirExpr::new(
                HirNodeId::new(0),
                Span::new(0, 1),
                HirType::Unit,
                build(Box::new(local_operand(ARGUMENT))),
            );
            assert!(!scene.keeps(&view, ARGUMENT));
        }
    }

    /// A part read and copied keeps nothing. A callee nothing proves to let go of what it
    /// was lent is still asked, inside the part that calls it.
    #[test]
    fn test_exit_retention_a_joined_string_keeps_only_what_a_part_calls_with() {
        let scene = ExitScene::new().with_callee(&[Borrowed]);
        let called = CallSketch::function(CALLEE)
            .on(local_operand(SECOND_SOURCE))
            .returning(HirType::String);
        let joined = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::String,
            HirExprKind::StringConcat {
                parts: vec![local_operand(ARGUMENT), called],
            },
        );
        assert!(!scene.keeps(&joined, ARGUMENT));
        assert!(scene.keeps(&joined, SECOND_SOURCE));
    }

    /// A concat copies each segment into a buffer of its own, so no source is
    /// named by the result — even when a segment is a call nothing proves. The
    /// whole subtree is pruned, or a returned concat would leak both sources.
    #[test]
    fn test_exit_retention_array_concat_prunes_even_unproven_segments() {
        let scene = ExitScene::new().with_callee(&[Borrowed]);
        let unproven_segment = CallSketch::function(CALLEE)
            .on(local_operand(ARGUMENT))
            .returning_a_buffer();
        let concat = ExitScene::spread_concat(vec![unproven_segment, local_operand(SECOND_SOURCE)]);
        assert!(scene.retained_by(&concat).is_empty());
    }

    /// The shape the defect was found in: a `string`-returning callee nothing
    /// proves mints holds its borrowed argument. Here that argument is the
    /// receiver —
    ///
    ///     fn firstOf(l : ArrayList<string>) : string { return l.get(0) ?? ""; }
    ///
    /// — and the result is the element the list's own buffer still holds. The
    /// convention says the caller keeps `l` alive across the call; it says
    /// nothing about the bytes that come back, and releasing `l` at the same
    /// exit frees them.
    #[test]
    fn test_exit_retention_an_unproven_string_callee_keeps_its_borrowed_argument() {
        let scene = ExitScene::new().with_callee(&[Borrowed]);
        let call = CallSketch::function(CALLEE)
            .on(local_operand(ARGUMENT))
            .returning(HirType::String);
        assert!(scene.keeps(&call, ARGUMENT));
    }

    /// …through the receiver rather than a parameter, which no target kind
    /// excuses: the same callee reached as a method hands back a field of
    /// `self` just as readily, and a target-kind filter here is what let the
    /// release through.
    #[test]
    fn test_exit_retention_an_unproven_string_method_keeps_its_borrowed_receiver() {
        let scene = ExitScene::new()
            .with_callee(&[Borrowed])
            .with_method_resolving_to_the_callee();
        let call = CallSketch::method()
            .on(local_operand(ARGUMENT))
            .returning(HirType::String);
        assert!(scene.keeps(&call, ARGUMENT));
    }

    /// The one `string` result that is pruned: the callee is proven to hand
    /// back a buffer it minted, so the result reaches none of its operands.
    /// Without this the rule would hold every operand of every `string` call —
    /// a leak for `"a" + b` and everything shaped like it.
    #[test]
    fn test_exit_retention_a_proven_string_producer_prunes_its_borrowed_argument() {
        let scene = ExitScene::new()
            .with_callee(&[Borrowed])
            .with_string_producer();
        let call = CallSketch::function(CALLEE)
            .on(local_operand(ARGUMENT))
            .returning(HirType::String);
        assert!(scene.retained_by(&call).is_empty());
    }

    /// The scalar arm is not "not a `String`" — a nullable `string` carries
    /// storage and holds its operand too. This is the shape the release was
    /// observed through: the `??` of a list getter, whose `Nullable(string)`
    /// result a frame freed the list under.
    #[test]
    fn test_exit_retention_an_unproven_nullable_string_result_keeps_its_operand() {
        let scene = ExitScene::new().with_callee(&[Borrowed]);
        let call = CallSketch::function(CALLEE)
            .on(local_operand(ARGUMENT))
            .returning(HirType::Nullable(Box::new(HirType::String)));
        assert!(scene.keeps(&call, ARGUMENT));
    }

    /// A scalar result is its bits: the caller receives a copy, so no operand's
    /// storage is reachable from it and the borrowed argument stays freeable.
    /// The pruning that survives, and the reason the rule asks about the
    /// result's shape rather than holding every operand of every call.
    #[test]
    fn test_exit_retention_a_scalar_result_prunes_its_borrowed_argument() {
        let scene = ExitScene::new().with_callee(&[Borrowed]);
        let call = CallSketch::function(CALLEE)
            .on(local_operand(ARGUMENT))
            .returning(HirType::I64);
        assert!(scene.releases(&call, ARGUMENT));
    }

    /// `Unit` names no storage at all, so the operands are freeable again —
    /// held only where the callee's own convention parks them, which the
    /// pruned arm still asks.
    #[test]
    fn test_exit_retention_a_unit_result_prunes_its_borrowed_argument() {
        let scene = ExitScene::new().with_callee(&[Borrowed]);
        let call = CallSketch::function(CALLEE)
            .on(local_operand(ARGUMENT))
            .returning(HirType::Unit);
        assert!(scene.releases(&call, ARGUMENT));
    }

    /// The fallback is still not a blanket prune: an `own` argument of a
    /// `string`-returning callee is held whatever the result proves.
    #[test]
    fn test_exit_retention_an_own_argument_of_a_string_callee_is_kept() {
        let scene = ExitScene::new().with_callee(&[Owned]);
        let call = CallSketch::function(CALLEE)
            .on(local_operand(ARGUMENT))
            .returning(HirType::String);
        assert!(scene.keeps(&call, ARGUMENT));
    }

    /// A shared result keeps a borrowed argument too. The counted object is off
    /// the single-owner ledger, so the verdict has no identity claim to make
    /// about it, and a factory handing back something built over the operand's
    /// storage is not something this pass can rule out. Held, therefore — the
    /// leak side, as everywhere in this rule.
    #[test]
    fn test_exit_retention_a_shared_result_keeps_a_borrowed_argument() {
        let scene = ExitScene::new().with_callee(&[Borrowed]);
        let call = CallSketch::function(CALLEE)
            .on(local_operand(ARGUMENT))
            .returning(HirType::HeapShared(Box::new(HirType::I8)));
        assert!(scene.keeps(&call, ARGUMENT));
    }

    /// A by-value `User` result IS in the domain: a struct or enum the caller
    /// comes to own is exactly what the ledger files. An unproven callee
    /// returning one holds its arguments.
    #[test]
    fn test_exit_retention_a_by_value_user_result_is_inside_the_domain() {
        let scene = ExitScene::new().with_callee(&[Borrowed]);
        let call = CallSketch::function(CALLEE)
            .on(local_operand(ARGUMENT))
            .returning(ExitScene::user_value());
        assert!(scene.keeps(&call, ARGUMENT));
    }

    /// A callee every return of which builds a scalar buffer where it returns
    /// it reaches none of its operands, so the borrowed argument is freeable.
    #[test]
    fn test_exit_retention_a_fresh_scalar_buffer_producer_prunes_its_borrowed_argument() {
        let scene = ExitScene::new().with_callee_returning_a_new_scalar_buffer();
        let call = CallSketch::function(CALLEE)
            .on(local_operand(ARGUMENT))
            .returning(ExitScene::scalar_buffer());
        assert!(scene.releases(&call, ARGUMENT));
    }

    /// The proof is about a buffer result: a call to the same callee typed as
    /// anything else (a coroutine's future, an object) names more than the
    /// buffer, and keeps the argument.
    #[test]
    fn test_exit_retention_a_proven_buffer_callee_with_a_non_buffer_result_keeps_its_argument() {
        let scene = ExitScene::new().with_callee_returning_a_new_scalar_buffer();
        let call = CallSketch::function(CALLEE)
            .on(local_operand(ARGUMENT))
            .returning(ExitScene::user_value());
        assert!(scene.keeps(&call, ARGUMENT));
    }

    /// …and the same call to a callee nothing proves builds a new buffer keeps
    /// the argument.
    #[test]
    fn test_exit_retention_a_scalar_buffer_callee_without_the_proof_keeps_its_argument() {
        let scene = ExitScene::new()
            .with_callee_returning_a_new_scalar_buffer()
            .without_the_buffer_proof();
        let call = CallSketch::function(CALLEE)
            .on(local_operand(ARGUMENT))
            .returning(ExitScene::scalar_buffer());
        assert!(scene.keeps(&call, ARGUMENT));
    }

    /// A verdict index the table does not reach — a callee resolved to a
    /// `FunctionId` past the end of the computed verdicts — is `Unproven`,
    /// not "absent, therefore fine". A short table must not silently license
    /// the release this rule exists to withhold.
    #[test]
    fn test_exit_retention_a_verdict_index_past_the_table_reads_as_unproven() {
        let scene = ExitScene::new().with_callee(&[Borrowed]);
        let call = CallSketch::function(CALLEE)
            .on(local_operand(ARGUMENT))
            .returning_a_buffer();
        assert!(scene.keeps(&call, ARGUMENT));
    }

    /// `return parse(table, …)` where `parse` provably hands back a fresh array
    /// whose live slots are the caller's: the result reaches none of `table`'s
    /// storage, so the exit may release it.
    #[test]
    fn test_exit_retention_prunes_the_operand_of_an_owned_array_producer() {
        let scene = ExitScene::new()
            .with_callee(&[Borrowed])
            .with_callee_returning_an_owned_array();
        let call = CallSketch::function(CALLEE)
            .on(local_operand(ARGUMENT))
            .returning(ExitScene::owned_element_buffer());
        assert!(scene.releases(&call, ARGUMENT));
    }

    /// The same call with no verdict keeps the operand: nothing says the result
    /// cannot name what `table` owns.
    #[test]
    fn test_exit_retention_keeps_the_operand_of_an_unproven_array_callee() {
        let scene = ExitScene::new().with_callee(&[Borrowed]);
        let call = CallSketch::function(CALLEE)
            .on(local_operand(ARGUMENT))
            .returning(ExitScene::owned_element_buffer());
        assert!(scene.keeps(&call, ARGUMENT));
    }

    /// `arr[0] = s` yielding a string hands out the stored value and nothing of
    /// the array it was stored into: walking the target's receiver would hold
    /// the array's buffer past its release at this exit.
    #[test]
    fn test_exit_retention_an_index_store_of_a_string_keeps_the_value_not_the_array() {
        let scene = ExitScene::new();
        let stored = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::String,
            HirExprKind::Local(SECOND_SOURCE),
        );
        let store = index_store(stored);
        assert!(scene.keeps(&store, SECOND_SOURCE));
        assert!(scene.releases(&store, ARGUMENT));
    }

    /// `arr[0] = value` with the array as receiver, the store a block tail can
    /// hand out.
    fn index_store(value: HirExpr) -> HirExpr {
        let index = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I64,
            HirExprKind::IntLiteral(0),
        );
        let target = HirLValue::Index {
            receiver: Box::new(local_operand(ARGUMENT)),
            idx: Box::new(index),
            idx_signedness: Default::default(),
            check: Default::default(),
            len_source: Default::default(),
            bytes: Default::default(),
        };
        let ty = value.ty.clone();
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            ty,
            HirExprKind::Assign(HirAssignExpr {
                target,
                value: Box::new(value),
            }),
        )
    }

    /// `f(buf)` yielding a scalar, where `f` takes `buf` as `own`: the callee
    /// parks the buffer past its return, so a scalar result does not license
    /// releasing the operand at this exit.
    #[test]
    fn test_exit_retention_a_scalar_result_keeps_an_own_argument_the_callee_parks() {
        let scene = ExitScene::new().with_callee(&[Owned]);
        let call = CallSketch::function(CALLEE)
            .on(local_operand(ARGUMENT))
            .returning(HirType::I64);
        assert!(scene.keeps(&call, ARGUMENT));
    }

    /// A weak view passed to a call that may return storage counts for itself,
    /// so the handle it was made from is not kept by the call: keeping it would
    /// leave the strong count one too high and the object would never be freed.
    #[test]
    fn test_exit_retention_a_weak_view_passed_to_a_holding_call_does_not_keep_its_handle() {
        let scene = ExitScene::new().with_callee(&[Borrowed]);
        let view = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::Unit,
            HirExprKind::Downgrade(Box::new(local_operand(ARGUMENT))),
        );
        let call = CallSketch::function(CALLEE).on(view).returning_a_buffer();
        assert!(scene.releases(&call, ARGUMENT));
    }

    /// A by-value `User` result is not a scalar and not an array, so the owned
    /// array proof does not prune the operand of a call that returns one.
    #[test]
    fn test_exit_retention_a_by_value_user_result_is_not_pruned_by_an_owned_array_proof() {
        let scene = ExitScene::new()
            .with_callee(&[Borrowed])
            .with_callee_returning_an_owned_array();
        let call = CallSketch::function(CALLEE)
            .on(local_operand(ARGUMENT))
            .returning(ExitScene::user_value());
        assert!(scene.keeps(&call, ARGUMENT));
    }

    /// The scalar-buffer proof covers only scalar buffers: a result that is an
    /// array of owned elements may hold the operand's storage in its slots, so
    /// the operand is kept even though the callee is proven to build a buffer.
    #[test]
    fn test_exit_retention_an_owned_element_buffer_is_not_pruned_by_a_scalar_buffer_proof() {
        let scene = ExitScene::new().with_callee_returning_a_new_scalar_buffer();
        let call = CallSketch::function(CALLEE)
            .on(local_operand(ARGUMENT))
            .returning(ExitScene::owned_element_buffer());
        assert!(scene.keeps(&call, ARGUMENT));
    }

    /// A scalar-returning call whose borrowed argument is itself a call returning
    /// a buffer: the scalar result names nothing, so the walk never reaches the
    /// inner call and the local it reads is released.
    #[test]
    fn test_exit_retention_a_scalar_result_does_not_walk_into_a_borrowed_argument() {
        let scene = ExitScene::new()
            .with_callee(&[Borrowed])
            .with_callee(&[Borrowed]);
        let inner = CallSketch::function(INNER_CALLEE)
            .on(local_operand(ARGUMENT))
            .returning_a_buffer();
        let outer = CallSketch::function(CALLEE)
            .on(inner)
            .returning(HirType::I64);
        assert!(scene.releases(&outer, ARGUMENT));
    }

    /// A scalar inner call inside a buffer-returning outer call: the inner result
    /// is bits, so the operand it reads is not held by the outer result.
    #[test]
    fn test_exit_retention_a_scalar_inner_call_does_not_hold_the_outer_operand() {
        let scene = ExitScene::new()
            .with_callee(&[Borrowed])
            .with_callee(&[Borrowed]);
        let inner = CallSketch::function(INNER_CALLEE)
            .on(local_operand(ARGUMENT))
            .returning(HirType::I64);
        let outer = CallSketch::function(CALLEE).on(inner).returning_a_buffer();
        assert!(scene.retained_by(&outer).is_empty());
    }

    /// A string result from a callee the producer proof covers still keeps an
    /// argument the callee took as `own`: the callee parks it, whatever the
    /// result is made of.
    #[test]
    fn test_exit_retention_a_proven_string_producer_keeps_an_own_argument() {
        let scene = ExitScene::new()
            .with_callee(&[Owned])
            .with_string_producer();
        let call = CallSketch::function(CALLEE)
            .on(local_operand(ARGUMENT))
            .returning(HirType::String);
        assert!(scene.keeps(&call, ARGUMENT));
    }
}
