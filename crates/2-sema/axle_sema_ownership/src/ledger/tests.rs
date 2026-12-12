//! The exactly-once discipline, exercised operation by operation and over
//! every ordering of the operations that can disagree.

use std::collections::BTreeSet;

use super::super::backing::BackingId;
use super::*;

/// A release plan stand-in — the kernel never inspects one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Plan(u8);

/// A withholding reason stand-in. Two variants, because the reason exists
/// precisely so a producer can tell them apart: a discipline that is
/// exactly-balanced keeps its release through a move and drops it only
/// through a genuine consumption, so it asks *why* rather than *whether*.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Why {
    MovedOut,
    Consumed,
}

type L = ReleaseLedger<&'static str, Plan>;

/// A claim on storage this body acquired — the ordinary shape, spelled
/// once so the tests below read as they did before the origin became the
/// first link.
fn claim<R>(l: &mut ReleaseLedger<&'static str, Plan, R>, name: &'static str, plan: Plan) -> Claim {
    l.originate(name, Origin::Acquired);
    ReleaseLedger::claim(l, name, plan)
}

#[test]
fn test_a_second_claim_on_one_backing_is_refused_not_filed() {
    let mut l = L::new();
    assert_eq!(claim(&mut l, "a", Plan(1)), Claim::Granted(BackingId(0)));
    assert_eq!(claim(&mut l, "a", Plan(2)), Claim::Held(BackingId(0)));
    assert_eq!(l.len(), 1, "the refused claim must not be filed");
    assert_eq!(l.plan(&"a"), Some(&Plan(1)), "the first plan stands");
}

#[test]
fn test_an_alias_of_a_claimed_backing_is_told_it_is_second() {
    // `let b = a` — one buffer, two names. The producer that files against
    // `b` need not have recognised the alias.
    let mut l = L::new();
    let _ = claim(&mut l, "a", Plan(1));
    let _ = l.alias("b", "a");
    assert!(matches!(claim(&mut l, "b", Plan(2)), Claim::Held(_)));
    assert_eq!(l.len(), 1);
    assert!(l.holds_release(&"a"));
    assert!(!l.holds_release(&"b"), "the alias releases nothing");
}

#[test]
fn test_aliasing_after_both_claimed_keeps_the_canonical_owner() {
    // The two producers each filed before the alias was known — the case a
    // skip set discovers too late. The merge drops one, and says which.
    let mut l = L::new();
    let _ = claim(&mut l, "a", Plan(1));
    let _ = claim(&mut l, "c", Plan(2));
    let d = l.alias("a", "c");
    assert_eq!(d.superseded, Some("a"), "the alias source loses its filing");
    assert_eq!(l.len(), 1);
    assert_eq!(
        l.plan(&"a"),
        Some(&Plan(2)),
        "c's plan releases the shared backing"
    );
    assert!(l.holds_release(&"c"));
}

#[test]
fn test_aliasing_moves_a_lone_filing_onto_the_merged_backing() {
    // Only the absorbed side had filed: the release survives, re-keyed.
    let mut l = L::new();
    let _ = claim(&mut l, "a", Plan(1));
    l.declare("c");
    let _ = l.alias("a", "c");
    assert_eq!(l.len(), 1);
    assert_eq!(l.plan(&"c"), Some(&Plan(1)));
    assert!(l.holds_release(&"a"), "the filer keeps holding it");
}

#[test]
fn test_withholding_refuses_a_later_claim_and_drops_an_earlier_one() {
    // Order-independence is the point: a pre-walk may record the user's
    // own `free` before or after the walk that would file the scope-exit
    // release, with the same result.
    let mut before = L::new();
    let _ = before.withhold("a", ());
    assert!(matches!(before.claim("a", Plan(1)), Claim::Withheld(_)));
    assert!(before.is_empty());

    let mut after = L::new();
    let _ = claim(&mut after, "a", Plan(1));
    let d = after.withhold("a", ());
    assert_eq!(d.superseded, Some("a"));
    assert!(after.is_empty());
}

#[test]
fn test_a_withholding_reaches_every_name_of_the_backing() {
    // `drop a; let b = a;` — `b` inherits the fact, whichever order the
    // two are discovered in.
    let mut l = L::new();
    let _ = l.withhold("a", ());
    let _ = l.alias("b", "a");
    assert!(l.is_withheld(&"b"));
    assert!(matches!(claim(&mut l, "b", Plan(1)), Claim::Withheld(_)));

    let mut other = L::new();
    let _ = claim(&mut other, "c", Plan(1));
    let _ = other.withhold("d", ());
    // `c = d` — d's storage is released elsewhere, so c's filing must go.
    let displaced = other.alias("d", "c");
    assert_eq!(displaced.superseded, Some("c"));
    assert!(other.is_empty());
    assert!(other.is_withheld(&"c"));
}

#[test]
fn test_a_withholding_carries_its_reason_to_every_name_of_the_backing() {
    // Not every producer treats every reason alike: one whose discipline is
    // exactly-balanced keeps its release through a move and drops it only
    // through a genuine consumption, so it asks *why* rather than *whether*.
    let mut l: ReleaseLedger<&'static str, Plan, Why> = ReleaseLedger::new();
    let _ = l.withhold("a", Why::Consumed);
    let _ = l.alias("b", "a");
    assert_eq!(l.withheld_reason(&"b"), Some(&Why::Consumed));

    // The first answer stands: a second withholding of the same backing
    // does not rewrite why it was already spoken for.
    let _ = l.withhold("b", Why::MovedOut);
    assert_eq!(l.withheld_reason(&"a"), Some(&Why::Consumed));
    assert_eq!(l.withheld_reason(&"ghost"), None);
}

#[test]
fn test_withdraw_reopens_the_backing_where_withhold_closes_it() {
    let mut l = L::new();
    let _ = claim(&mut l, "a", Plan(1));
    assert!(l.withdraw(&"a"), "there was a filing to retract");
    assert!(l.is_empty());
    assert!(
        claim(&mut l, "a", Plan(2)).is_granted(),
        "a retraction leaves the backing claimable"
    );
    assert!(
        !l.withdraw(&"ghost"),
        "a name nobody declared filed nothing"
    );
}

/// The **shape** of the storage outlives every change of releaser.
///
/// Who frees a buffer is a question with "nobody here" among its answers;
/// what the buffer looks like is not, and the consumer performing the other
/// release needs it. Keeping the two together is what forced a second table
/// beside the ledger, written at the same site from the same value.
#[test]
fn test_the_plan_survives_a_withholding_and_a_retraction() {
    let mut l: ReleaseLedger<&'static str, Plan, Why> = ReleaseLedger::new();
    let _ = claim(&mut l, "a", Plan(7));
    let _ = l.withhold("a", Why::MovedOut);
    assert_eq!(
        l.plan(&"a"),
        Some(&Plan(7)),
        "the storage did not change because its releaser did"
    );
    assert!(!l.holds_release(&"a"), "and nothing here releases it");

    let mut m = L::new();
    let _ = m.claim("b", Plan(8));
    m.withdraw(&"b");
    assert_eq!(m.plan(&"b"), Some(&Plan(8)));
}

/// A plan reaches the ledger even when the claim is refused outright — the
/// order a producer discovers the two facts in must not decide whether the
/// shape is known.
#[test]
fn test_a_refused_claim_still_records_the_shape() {
    let mut l: ReleaseLedger<&'static str, Plan, Why> = ReleaseLedger::new();
    let _ = l.withhold("a", Why::Consumed);
    assert!(matches!(claim(&mut l, "a", Plan(3)), Claim::Withheld(_)));
    assert_eq!(
        l.plan(&"a"),
        Some(&Plan(3)),
        "withheld before the claim, and the shape is still the claim's"
    );
}

/// The shape follows its storage onto a merged backing, and the root's own
/// answer stands — the same first-answer-wins the filing and the
/// withholding follow.
#[test]
fn test_an_alias_carries_the_plan_onto_the_merged_backing() {
    let mut l = L::new();
    let _ = claim(&mut l, "src", Plan(1));
    let _ = l.alias("dst", "src");
    assert_eq!(l.plan(&"dst"), Some(&Plan(1)));

    let mut m = L::new();
    let _ = m.claim("root", Plan(1));
    let _ = m.claim("other", Plan(2));
    let _ = m.alias("other", "root");
    assert_eq!(m.plan(&"other"), Some(&Plan(1)), "the root's plan stands");
}

#[test]
fn test_rebinding_a_place_hands_the_abandoned_storage_to_its_alias() {
    // `let old = self.f;` — the container releases the field, so `old`
    // owes nothing. Then `self.f = malloc(...)`: the container will
    // release the *new* buffer, and the old one is `old`'s to free.
    let mut l = L::new();
    let _ = claim(&mut l, "self.f", Plan(9));
    let _ = l.alias("old", "self.f");
    assert!(matches!(claim(&mut l, "old", Plan(1)), Claim::Held(_)));

    assert!(l.withdraw(&"self.f"), "the container's filing is retracted");
    l.rebind("self.f");
    assert!(
        claim(&mut l, "old", Plan(1)).is_granted(),
        "the abandoned buffer is the surviving alias's to release"
    );
    assert!(
        claim(&mut l, "self.f", Plan(2)).is_granted(),
        "the field's new storage is a backing of its own"
    );
    assert_eq!(l.len(), 2, "two buffers, two releases");
}

/// Two aliases of one container field, then the field is reassigned. Only
/// the first alias may free the abandoned buffer — the second would
/// double-free it, which is what a per-alias promotion list does.
#[test]
fn test_a_second_alias_of_an_abandoned_field_gets_no_release() {
    let mut l = L::new();
    let _ = claim(&mut l, "self.f", Plan(9));
    let _ = l.alias("a", "self.f");
    let _ = l.alias("b", "self.f");
    l.withdraw(&"self.f");
    l.rebind("self.f");
    assert!(claim(&mut l, "a", Plan(1)).is_granted());
    assert!(
        matches!(claim(&mut l, "b", Plan(2)), Claim::Held(_)),
        "one abandoned buffer gets one release, however many names reach it"
    );
}

#[test]
fn test_claims_iterate_in_declaration_order() {
    let mut l = L::new();
    for (n, p) in [("a", 1u8), ("b", 2), ("c", 3)] {
        let _ = claim(&mut l, n, Plan(p));
    }
    let seen: Vec<_> = l.claims().map(|(k, p)| (*k, p.0)).collect();
    assert_eq!(seen, vec![("a", 1), ("b", 2), ("c", 3)]);
}

/// The guarantee, over every ordering of a small operation soup: whatever
/// sequence of claims, aliases and withholdings a caller performs, no
/// backing ever carries two releases, and no withheld backing carries one.
///
/// Exhaustive rather than sampled — the failure this structure exists to
/// prevent is a pair of producers meeting in an order nobody drew. The
/// soup holds three independent groups on purpose: `a`/`b` collide (both
/// claimed, then aliased), `c` is claimed and withheld, and `z` is
/// untouched, so every ordering ends with two live releases over two
/// backings and the uniqueness check has something to be about.
#[test]
fn prop_one_backing_never_carries_two_releases_under_any_operation_order() {
    #[derive(Clone, Copy, Debug)]
    enum Op {
        Claim(&'static str),
        Withhold(&'static str),
        Alias(&'static str, &'static str),
    }
    let ops = [
        Op::Claim("a"),
        Op::Claim("b"),
        Op::Alias("b", "a"),
        Op::Claim("c"),
        Op::Withhold("c"),
        Op::Claim("z"),
    ];
    let n = ops.len();
    let mut checked = 0usize;
    let mut orders_that_superseded = 0usize;
    // Every permutation of the six operations (720), by Lehmer code.
    for code in 0..720usize {
        let mut pool: Vec<Op> = ops.to_vec();
        let mut order = Vec::with_capacity(n);
        let mut rest = code;
        for slot in (1..=n).rev() {
            let pick = rest % slot;
            rest /= slot;
            order.push(pool.remove(pick));
        }
        let mut l = L::new();
        for k in ["a", "b", "c", "z"] {
            l.originate(k, Origin::Acquired);
        }
        let mut superseded_here = false;
        for (i, op) in order.iter().enumerate() {
            match *op {
                Op::Claim(k) => {
                    let _ = l.claim(k, Plan(i as u8));
                }
                Op::Withhold(k) => {
                    superseded_here |= l.withhold(k, ()).superseded.is_some();
                }
                Op::Alias(k, of) => {
                    superseded_here |= l.alias(k, of).superseded.is_some();
                }
            }
        }
        let mut per_backing: BTreeSet<usize> = Default::default();
        for (name, _) in l.claims() {
            let b = l.backing_of(name).expect("a filed name is interned");
            assert!(
                per_backing.insert(b.index()),
                "two releases on backing {b:?} for order {order:?}"
            );
            assert!(
                !l.is_withheld(name),
                "a withheld backing kept a filing for order {order:?}"
            );
        }
        assert_eq!(
            l.len(),
            2,
            "the a/b collision leaves one release and `z` the other, for order {order:?}"
        );
        checked += 1;
        if superseded_here {
            orders_that_superseded += 1;
        }
    }
    assert_eq!(checked, 720, "every ordering was exercised");
    assert!(
        orders_that_superseded > 0,
        "no ordering ever displaced a filing, so the collapse was never tested"
    );
}

// ── the first link: origin ────────────────────────────────────────────

#[test]
fn test_a_claim_on_storage_nobody_vouched_for_is_unproven() {
    let mut l = L::new();
    l.declare("result");
    assert_eq!(l.claim("result", Plan(1)), Claim::Unproven(BackingId(0)));
    assert!(l.is_empty(), "an unproven claim files nothing");
    assert_eq!(
        l.plan(&"result"),
        Some(&Plan(1)),
        "the shape is still recorded"
    );
    assert_eq!(l.origin(&"result"), None);
}

#[test]
fn test_a_stated_origin_lets_the_claim_through_whichever_came_first() {
    // Origin then claim.
    let mut l = L::new();
    l.originate("a", Origin::Acquired);
    assert!(l.claim("a", Plan(1)).is_granted());
    // Claim then origin then claim: the first refusal filed nothing, so
    // the backing is still open once its origin is known.
    let mut l = L::new();
    assert!(matches!(l.claim("b", Plan(1)), Claim::Unproven(_)));
    l.originate("b", Origin::Acquired);
    assert!(l.claim("b", Plan(2)).is_granted());
    assert_eq!(l.plan(&"b"), Some(&Plan(1)), "the first plan stands");
}

#[test]
fn test_held_storage_may_be_claimed_to_say_who_releases_it() {
    // `let b = obj.f` — the field is Held; claiming it with a plan that
    // emits nothing is how a later alias is told it is second.
    let mut l = L::new();
    l.originate("obj.f", Origin::Held);
    assert!(l.claim("obj.f", Plan(0)).is_granted());
    let _ = l.alias("b", "obj.f");
    assert!(matches!(l.claim("b", Plan(9)), Claim::Held(_)));
    assert_eq!(l.origin(&"b"), Some(Origin::Held));
}

#[test]
fn test_an_origin_follows_an_alias_onto_a_backing_that_had_none() {
    // `let b = a` where only `b`'s producer knew the storage was acquired.
    let mut l = L::new();
    l.declare("a");
    l.originate("b", Origin::Acquired);
    let _ = l.alias("b", "a");
    assert_eq!(l.origin(&"a"), Some(Origin::Acquired));
    assert!(l.claim("a", Plan(1)).is_granted());
}

#[test]
fn test_the_first_origin_stands_across_an_alias() {
    let mut l = L::new();
    l.originate("a", Origin::Held);
    l.originate("b", Origin::Acquired);
    let _ = l.alias("b", "a");
    assert_eq!(
        l.origin(&"b"),
        Some(Origin::Held),
        "the canonical owner's answer"
    );
}

#[test]
fn test_a_rebound_place_starts_with_no_origin() {
    let mut l = L::new();
    l.originate("self.f", Origin::Held);
    l.rebind("self.f");
    assert_eq!(l.origin(&"self.f"), None, "the store says what it placed");
    assert!(matches!(l.claim("self.f", Plan(1)), Claim::Unproven(_)));
}

// ── the reassignment: repoint ─────────────────────────────────────────

/// `let a = malloc(); let b = a; let c = malloc(); a = c;` — the release
/// `a` held passes to `b`, which still reaches the first buffer.
#[test]
fn test_repoint_hands_the_release_to_the_name_left_behind() {
    let mut l = L::new();
    assert!(claim(&mut l, "a", Plan(1)).is_granted());
    let _ = l.alias("b", "a");
    assert!(claim(&mut l, "c", Plan(2)).is_granted());
    let r = l.repoint("a", "c");
    assert_eq!(r.successor, Some("b"));
    assert_eq!(r.abandoned, None);
    assert_eq!(l.holder(&"b"), Some(&"b"), "`b` releases the old buffer");
    assert_eq!(l.holder(&"a"), Some(&"c"), "`c` still releases the new one");
    assert_eq!(l.len(), 2, "two buffers, two releases");
    assert!(matches!(l.claim("a", Plan(3)), Claim::Held(_)));
}

#[test]
fn test_repoint_of_the_last_name_withdraws_and_reports_abandonment() {
    let mut l = L::new();
    assert!(claim(&mut l, "a", Plan(1)).is_granted());
    assert!(claim(&mut l, "c", Plan(2)).is_granted());
    let r = l.repoint("a", "c");
    assert_eq!(r.successor, None);
    assert_eq!(r.abandoned, Some(BackingId(0)));
    assert_eq!(l.len(), 1, "the old buffer's release was withdrawn");
    assert!(
        l.unaccounted().any(|b| b == BackingId(0)),
        "the abandoned buffer is what nobody decided about"
    );
    assert_eq!(l.plan(&"a"), Some(&Plan(2)), "`a` reads the joined backing");
}

#[test]
fn test_repoint_leaves_the_joined_backing_untouched() {
    let mut l = L::new();
    let _ = claim(&mut l, "a", Plan(1));
    l.originate("c", Origin::Acquired);
    let _ = l.withhold("c", ());
    let r = l.repoint("a", "c");
    assert_eq!(r.successor, None);
    assert!(l.is_withheld(&"a"), "`a` now reaches withheld storage");
    assert!(matches!(l.claim("a", Plan(3)), Claim::Withheld(_)));
}

#[test]
fn test_repoint_by_a_name_that_did_not_hold_the_release_moves_nothing() {
    let mut l = L::new();
    let _ = claim(&mut l, "a", Plan(1));
    let _ = l.alias("b", "a");
    let _ = claim(&mut l, "c", Plan(2));
    let r = l.repoint("b", "c");
    assert_eq!(r.successor, None, "`a` held it and still does");
    assert_eq!(l.holder(&"a"), Some(&"a"));
}

/// Every ordering of a declaration, an alias, a reassignment and a hand
/// free: one release per backing, and the release of the buffer the
/// reassigned name left is held by exactly one of the names still
/// reaching it.
#[test]
fn prop_a_reassignment_never_leaves_a_backing_with_two_releases() {
    #[derive(Clone, Copy, Debug)]
    enum Op {
        Claim(&'static str),
        Alias(&'static str, &'static str),
        Repoint(&'static str, &'static str),
        Withhold(&'static str),
    }
    let ops = [
        Op::Claim("a"),
        Op::Alias("b", "a"),
        Op::Claim("c"),
        Op::Repoint("a", "c"),
        Op::Withhold("c"),
        Op::Claim("z"),
    ];
    let n = ops.len();
    let mut orders_with_a_successor = 0usize;
    for code in 0..720usize {
        let mut pool: Vec<Op> = ops.to_vec();
        let mut order = Vec::with_capacity(n);
        let mut rest = code;
        for slot in (1..=n).rev() {
            let pick = rest % slot;
            rest /= slot;
            order.push(pool.remove(pick));
        }
        let mut l = L::new();
        for k in ["a", "b", "c", "z"] {
            l.originate(k, Origin::Acquired);
        }
        for (i, op) in order.iter().enumerate() {
            match *op {
                Op::Claim(k) => {
                    let _ = l.claim(k, Plan(i as u8));
                }
                Op::Alias(k, of) => {
                    let _ = l.alias(k, of);
                }
                Op::Repoint(k, of) => {
                    orders_with_a_successor += usize::from(l.repoint(k, of).successor.is_some());
                }
                Op::Withhold(k) => {
                    let _ = l.withhold(k, ());
                }
            }
        }
        let mut per_backing: BTreeSet<usize> = Default::default();
        for (name, _) in l.claims() {
            let b = l.backing_of(name).expect("a filed name is interned");
            assert!(
                per_backing.insert(b.index()),
                "two releases on backing {b:?} for order {order:?}"
            );
            assert!(
                l.backings.members(b).contains(name),
                "a release held by a name that no longer reaches it, for order {order:?}"
            );
            assert!(
                !l.is_withheld(name),
                "a withheld backing kept a filing for order {order:?}"
            );
        }
    }
    assert!(
        orders_with_a_successor > 0,
        "no ordering ever handed a release on, so the pass-over was never tested"
    );
}

// ── repoint × withhold: the interaction, not the operations ──────────

/// **The joined backing does not inherit the moved name's withholding.**
///
/// `drop a` marks the storage `a` reaches; `a = c` then makes `a` reach
/// `c`'s. The ledger records a withholding against a *backing*, so the
/// mark stays where it was and `c`'s storage is still filed — which is
/// correct here and is exactly the fact a consumer has to compensate for.
/// At runtime the by-hand release goes through the *name*, so it reaches
/// the joined storage, and a consumer that left this alone would
/// emit a scope-exit release of storage the author already freed.
///
/// Stated as a test because it is a contract, not an oversight: the kernel
/// cannot know whether the author's `free` runs before or after the store,
/// and guessing either way inside `repoint` would make the operation mean
/// two things.
#[test]
fn test_repoint_does_not_carry_the_moved_names_withholding_onto_the_joined_backing() {
    let mut l: ReleaseLedger<&'static str, Plan, Why> = ReleaseLedger::new();
    l.originate("a", Origin::Acquired);
    let _ = l.withhold("a", Why::MovedOut);
    l.originate("c", Origin::Acquired);
    assert!(ReleaseLedger::claim(&mut l, "c", Plan(2)).is_granted());

    let r = l.repoint("a", "c");

    assert_eq!(r.successor, None, "a withheld backing had nothing filed");
    assert!(
        !l.is_withheld(&"a"),
        "the name now reaches `c`'s storage, which nobody withheld"
    );
    assert_eq!(
        l.holder(&"a"),
        Some(&"c"),
        "the joined backing keeps its own releaser"
    );
}

/// The consumer's compensation for the fact above, expressed with the
/// operations the kernel already has: withhold the name *after* the move,
/// and the joined backing's filing is superseded — reported, so the
/// consumer can take it off its emission stack.
#[test]
fn test_withholding_a_name_after_a_repoint_supersedes_the_joined_filing() {
    let mut l: ReleaseLedger<&'static str, Plan, Why> = ReleaseLedger::new();
    l.originate("a", Origin::Acquired);
    let _ = l.withhold("a", Why::MovedOut);
    l.originate("c", Origin::Acquired);
    assert!(ReleaseLedger::claim(&mut l, "c", Plan(2)).is_granted());

    let _ = l.repoint("a", "c");
    let displaced = l.withhold("a", Why::MovedOut);

    assert_eq!(
        displaced.superseded,
        Some("c"),
        "`c` was emitting the release the by-hand one now performs"
    );
    assert!(l.is_withheld(&"c"), "both names reach withheld storage");
    assert_eq!(l.len(), 0, "nothing is left to emit at a scope exit");
}

/// A withholding is recorded against the backing, so after `let b = a` it
/// answers for **both** names. A consumer that asked the ledger "was this
/// name released by hand?" to decide whether a reassignment carries the
/// mark would get a yes for `a` because of a `drop b` — and withhold
/// storage for a release that never reaches it, leaking it.
///
/// The companion of `test_a_withholding_carries_its_reason_to_every_name_of_the_backing`,
/// read as the trap it sets rather than as the property it states.
#[test]
fn test_a_withholding_cannot_say_which_name_it_was_written_against() {
    let mut l: ReleaseLedger<&'static str, Plan, Why> = ReleaseLedger::new();
    l.originate("a", Origin::Acquired);
    let _ = l.alias("b", "a");
    let _ = l.withhold("b", Why::Consumed);

    assert!(
        l.is_withheld(&"a"),
        "one backing, one answer — the mark is not per name"
    );
    assert_eq!(l.withheld_reason(&"a"), Some(&Why::Consumed));
}

/// The two indexes of one withholding answer different questions, and the
/// pair is what a reassignment needs.
///
/// After `let b = a`, a `drop b` closes the storage both names reach —
/// `withheld_reason` says so for `a` too, which is right for "does this
/// still owe a scope-exit release". It is wrong for "does this release move
/// when this name does": the author wrote the free against `b`, and `b`
/// does not move when `a` is reassigned.
#[test]
fn test_a_withholding_is_readable_by_storage_and_by_the_name_it_names() {
    let mut l: ReleaseLedger<&'static str, Plan, Why> = ReleaseLedger::new();
    l.originate("a", Origin::Acquired);
    let _ = l.alias("b", "a");
    let _ = l.withhold("b", Why::Consumed);

    assert_eq!(
        l.withheld_reason(&"a"),
        Some(&Why::Consumed),
        "the storage is closed, whichever name reaches it"
    );
    assert_eq!(
        l.withheld_reason_against(&"b"),
        Some(&Why::Consumed),
        "and `b` is the name it was written against"
    );
    assert_eq!(
        l.withheld_reason_against(&"a"),
        None,
        "`a` had no release written against it, so none follows it"
    );
}

/// The name-indexed reading survives the move, which is the point of
/// keeping it: `drop a` releases whatever `a` holds when it runs, so after
/// `a = c` the caller can withhold `c`'s storage on the strength of it.
#[test]
fn test_a_withholding_against_a_name_still_reads_after_that_name_moves() {
    let mut l: ReleaseLedger<&'static str, Plan, Why> = ReleaseLedger::new();
    l.originate("a", Origin::Acquired);
    let _ = l.withhold("a", Why::MovedOut);
    l.originate("c", Origin::Acquired);
    assert!(ReleaseLedger::claim(&mut l, "c", Plan(2)).is_granted());

    let _ = l.repoint("a", "c");

    assert_eq!(
        l.withheld_reason_against(&"a"),
        Some(&Why::MovedOut),
        "the release was written against this name and travels with it"
    );
    assert_eq!(
        l.withheld_reason(&"a"),
        None,
        "while the storage it now reaches is nobody's yet"
    );
}

/// A name that has just inherited a release can itself be reassigned, and
/// the release passes on again rather than being lost.
#[test]
fn test_a_successor_that_is_itself_repointed_passes_the_release_on() {
    let mut l = L::new();
    assert!(claim(&mut l, "a", Plan(1)).is_granted());
    let _ = l.alias("b", "a");
    let _ = l.alias("d", "a");
    assert!(claim(&mut l, "c", Plan(2)).is_granted());

    let first = l.repoint("a", "c");
    assert_eq!(
        first.successor,
        Some("b"),
        "the first name still reaching it"
    );

    let second = l.repoint("b", "c");
    assert_eq!(second.successor, Some("d"), "and the next one after that");
    assert_eq!(l.holder(&"d"), Some(&"d"));
    assert_eq!(l.len(), 2, "still two buffers, still two releases");
}

/// A chain of reassignments through three backings leaves each one held by
/// a name that still reaches it, and abandons the ones nothing reaches.
#[test]
fn test_a_chain_of_reassignments_never_files_a_release_twice() {
    let mut l = L::new();
    assert!(claim(&mut l, "a", Plan(1)).is_granted());
    let _ = l.alias("b", "a");
    assert!(claim(&mut l, "c", Plan(2)).is_granted());
    assert!(claim(&mut l, "d", Plan(3)).is_granted());

    let to_c = l.repoint("a", "c");
    assert_eq!(to_c.successor, Some("b"));
    let to_d = l.repoint("a", "d");
    assert_eq!(
        to_d.successor, None,
        "`a` was not the releaser of `c`'s buffer, so nothing passed"
    );

    assert_eq!(l.holder(&"b"), Some(&"b"));
    assert_eq!(l.holder(&"c"), Some(&"c"));
    assert_eq!(l.holder(&"d"), Some(&"d"));
    assert_eq!(l.len(), 3, "three buffers, three releases, no duplicate");
}

/// Reassigning a name back onto the backing it started from does not give
/// it a second release: the backing already has one, held by the name that
/// stayed.
#[test]
fn test_repointing_back_onto_the_original_backing_files_nothing_new() {
    let mut l = L::new();
    assert!(claim(&mut l, "a", Plan(1)).is_granted());
    let _ = l.alias("b", "a");
    assert!(claim(&mut l, "c", Plan(2)).is_granted());

    let out = l.repoint("a", "c");
    assert_eq!(out.successor, Some("b"));
    let back = l.repoint("a", "b");
    assert_eq!(back.successor, None, "`a` held nothing to hand on");

    assert_eq!(l.holder(&"a"), Some(&"b"), "`b` is still the releaser");
    assert_eq!(l.len(), 2);
}

/// The buffer a reassignment abandons is visible to the floor as storage
/// this body acquired and nobody releases — the leak-by-omission reading,
/// which is what makes the leak a fact the compiler holds rather than an
/// absence.
#[test]
fn test_an_abandoned_backing_shows_up_as_acquired_and_unreleased() {
    let mut l = L::new();
    assert!(claim(&mut l, "a", Plan(1)).is_granted());
    assert!(claim(&mut l, "c", Plan(2)).is_granted());
    let before: Vec<BackingId> = l.unaccounted_acquired().collect();
    assert!(before.is_empty(), "both buffers had a releaser");

    let r = l.repoint("a", "c");

    assert_eq!(r.abandoned, Some(BackingId(0)));
    let after: Vec<BackingId> = l.unaccounted_acquired().collect();
    assert_eq!(
        after,
        vec![BackingId(0)],
        "the abandoned buffer is acquired storage nobody frees"
    );
}

/// Every ordering of a reassignment against a by-hand release: no backing
/// ever carries two releases, no withheld backing keeps a filing, and no
/// filed release is held by a name that has moved away.
///
/// The sibling property runs a reassignment against an alias; this one runs
/// it against the withholding, which is the pair that produced a double
/// free — the reassigned name's storage released both by the author and at
/// the scope exit.
#[test]
fn prop_a_reassignment_against_a_by_hand_release_never_files_twice() {
    #[derive(Clone, Copy, Debug)]
    enum Op {
        Claim(&'static str),
        Alias(&'static str, &'static str),
        Repoint(&'static str, &'static str),
        Withhold(&'static str),
        Withdraw(&'static str),
    }
    let ops = [
        Op::Claim("a"),
        Op::Claim("c"),
        Op::Alias("b", "a"),
        Op::Repoint("a", "c"),
        Op::Withhold("a"),
        Op::Withdraw("b"),
    ];
    let n = ops.len();
    let mut orders_that_withheld_after_a_move = 0usize;
    for code in 0..720usize {
        let mut pool: Vec<Op> = ops.to_vec();
        let mut order = Vec::with_capacity(n);
        let mut rest = code;
        for slot in (1..=n).rev() {
            let pick = rest % slot;
            rest /= slot;
            order.push(pool.remove(pick));
        }
        let mut l = L::new();
        for k in ["a", "b", "c"] {
            l.originate(k, Origin::Acquired);
        }
        let mut moved = false;
        for (i, op) in order.iter().enumerate() {
            match *op {
                Op::Claim(k) => {
                    let _ = l.claim(k, Plan(i as u8));
                }
                Op::Alias(k, of) => {
                    let _ = l.alias(k, of);
                }
                Op::Repoint(k, of) => {
                    let _ = l.repoint(k, of);
                    moved = true;
                }
                Op::Withhold(k) => {
                    let _ = l.withhold(k, ());
                    orders_that_withheld_after_a_move += usize::from(moved);
                }
                Op::Withdraw(k) => {
                    l.withdraw(&k);
                }
            }
        }
        let mut per_backing: BTreeSet<usize> = Default::default();
        for (name, _) in l.claims() {
            let b = l.backing_of(name).expect("a filed name is interned");
            assert!(
                per_backing.insert(b.index()),
                "two releases on backing {b:?} for order {order:?}"
            );
            assert!(
                l.backings.members(b).contains(name),
                "a release held by a name that moved away, for order {order:?}"
            );
            assert!(
                !l.is_withheld(name),
                "a withheld backing kept a filing for order {order:?}"
            );
        }
    }
    assert!(
        orders_that_withheld_after_a_move > 0,
        "no ordering withheld after a move, so the pair was never tested"
    );
}

/// The origin may arrive at any point, or never: a filed release always has
/// one behind it, and some ordering must have refused a claim for want of
/// it, or the gate was never exercised.
#[test]
fn prop_a_filed_release_always_has_an_origin_behind_it() {
    #[derive(Clone, Copy, Debug)]
    enum Op {
        Originate(&'static str),
        Claim(&'static str),
        Alias(&'static str, &'static str),
        Withhold(&'static str),
    }
    let ops = [
        Op::Originate("a"),
        Op::Claim("a"),
        Op::Alias("b", "a"),
        Op::Claim("b"),
        Op::Withhold("c"),
        Op::Claim("c"),
    ];
    let n = ops.len();
    let mut refused_unproven = 0usize;
    for code in 0..720usize {
        let mut pool: Vec<Op> = ops.to_vec();
        let mut order = Vec::with_capacity(n);
        let mut rest = code;
        for slot in (1..=n).rev() {
            let pick = rest % slot;
            rest /= slot;
            order.push(pool.remove(pick));
        }
        let mut l = L::new();
        for (i, op) in order.iter().enumerate() {
            match *op {
                Op::Originate(k) => {
                    l.originate(k, Origin::Acquired);
                }
                Op::Claim(k) => {
                    refused_unproven +=
                        usize::from(matches!(l.claim(k, Plan(i as u8)), Claim::Unproven(_)));
                }
                Op::Alias(k, of) => {
                    let _ = l.alias(k, of);
                }
                Op::Withhold(k) => {
                    let _ = l.withhold(k, ());
                }
            }
        }
        for (name, _) in l.claims() {
            assert!(
                l.origin(name).is_some(),
                "a release with no origin behind it, for order {order:?}"
            );
        }
    }
    assert!(refused_unproven > 0, "no ordering ever met the gate");
}

// ── refusals change nothing a caller can read ─────────────────────────

/// Everything a caller can read about one name, gathered in one value so a
/// refused call is judged by every fact it could have touched.
#[derive(Debug, PartialEq)]
struct Observed {
    filings: usize,
    holder: Option<&'static str>,
    plan: Option<Plan>,
    withheld: bool,
    origin: Option<Origin>,
}

fn observe<R>(l: &ReleaseLedger<&'static str, Plan, R>, name: &'static str) -> Observed {
    Observed {
        filings: l.len(),
        holder: l.holder(&name).copied(),
        plan: l.plan(&name).copied(),
        withheld: l.is_withheld(&name),
        origin: l.origin(&name),
    }
}

#[test]
fn test_a_claim_refused_as_withheld_changes_nothing_a_caller_can_read() {
    let mut l: ReleaseLedger<&'static str, Plan, Why> = ReleaseLedger::new();
    let _ = claim(&mut l, "a", Plan(1));
    let _ = l.withhold("a", Why::MovedOut);
    let before = observe(&l, "a");
    assert!(matches!(l.claim("a", Plan(2)), Claim::Withheld(_)));
    assert_eq!(observe(&l, "a"), before);
}

#[test]
fn test_a_claim_refused_as_unproven_changes_nothing_a_caller_can_read() {
    let mut l = L::new();
    l.declare("a");
    assert!(matches!(l.claim("a", Plan(1)), Claim::Unproven(_)));
    let before = observe(&l, "a");
    assert!(matches!(l.claim("a", Plan(2)), Claim::Unproven(_)));
    assert_eq!(observe(&l, "a"), before);
}

#[test]
fn test_aliasing_a_name_to_itself_changes_nothing_and_supersedes_nothing() {
    let mut l = L::new();
    let _ = claim(&mut l, "a", Plan(1));
    let before = observe(&l, "a");
    let d = l.alias("a", "a");
    assert_eq!(d.superseded, None, "a name is already its own storage");
    assert_eq!(observe(&l, "a"), before);
}

#[test]
fn test_repointing_a_name_onto_its_own_storage_moves_no_release() {
    let mut l = L::new();
    let _ = claim(&mut l, "a", Plan(1));
    let _ = l.alias("b", "a");
    let before = observe(&l, "a");
    let r = l.repoint("a", "a");
    assert_eq!(r.left, r.joined);
    assert_eq!((r.successor, r.abandoned), (None, None));
    assert_eq!(observe(&l, "a"), before);
    assert_eq!(
        l.holder(&"b"),
        Some(&"a"),
        "`a` still releases its own storage"
    );
}

// ── retraction ────────────────────────────────────────────────────────

#[test]
fn test_withdrawing_through_an_alias_retracts_the_one_filing_of_the_backing() {
    let mut l = L::new();
    let _ = claim(&mut l, "a", Plan(1));
    let _ = l.alias("b", "a");
    assert!(l.withdraw(&"b"), "the alias reaches the filed storage");
    assert!(l.is_empty());
    assert!(claim(&mut l, "a", Plan(2)).is_granted());
}

#[test]
fn test_withdrawing_a_withheld_backing_retracts_nothing_and_keeps_the_withholding() {
    let mut l = L::new();
    let _ = l.withhold("a", ());
    assert!(!l.withdraw(&"a"), "nothing is filed on a withheld backing");
    assert!(
        l.is_withheld(&"a"),
        "a retraction does not reopen storage released elsewhere"
    );
    assert!(matches!(l.claim("a", Plan(1)), Claim::Withheld(_)));
}

#[test]
fn test_withdrawing_twice_reports_the_first_retraction_only() {
    let mut l = L::new();
    let _ = claim(&mut l, "a", Plan(1));
    assert!(l.withdraw(&"a"));
    assert!(
        !l.withdraw(&"a"),
        "the second retraction has nothing left to take"
    );
}

#[test]
fn test_a_retracted_filing_is_claimable_through_an_alias_made_afterwards() {
    let mut l = L::new();
    let _ = claim(&mut l, "a", Plan(1));
    assert!(l.withdraw(&"a"));
    let _ = l.alias("b", "a");
    assert!(l.claim("b", Plan(2)).is_granted());
    assert_eq!(l.holder(&"a"), Some(&"b"));
}

#[test]
fn test_rebinding_a_withheld_place_gives_fresh_storage_that_is_not_withheld() {
    let mut l = L::new();
    let _ = l.withhold("self.f", ());
    let fresh = l.rebind("self.f");
    assert!(
        !l.is_withheld(&"self.f"),
        "the field names storage nobody released by hand"
    );
    assert_eq!(l.backing_of(&"self.f"), Some(fresh));
    assert!(
        matches!(l.claim("self.f", Plan(1)), Claim::Unproven(_)),
        "the fresh storage has no origin yet"
    );
}

// ── reassignment: the release is handed on, or it is abandoned ───────

#[test]
fn test_a_reassignment_hands_on_no_release_when_the_moved_name_held_none() {
    let mut l = L::new();
    l.originate("a", Origin::Acquired);
    let _ = l.alias("b", "a");
    assert!(claim(&mut l, "c", Plan(2)).is_granted());
    let r = l.repoint("a", "c");
    assert_eq!(
        r.successor, None,
        "nothing was filed for a successor to inherit"
    );
    assert!(
        l.claim("b", Plan(1)).is_granted(),
        "the old storage is open to the surviving alias"
    );
}

#[test]
fn test_a_reassignment_of_the_last_name_reports_abandonment_even_when_nothing_was_filed() {
    let mut l = L::new();
    l.originate("a", Origin::Acquired);
    assert!(claim(&mut l, "c", Plan(2)).is_granted());
    let r = l.repoint("a", "c");
    assert_eq!(r.abandoned, Some(BackingId(0)));
    assert_eq!(
        l.unaccounted_acquired().collect::<Vec<_>>(),
        vec![BackingId(0)],
        "the abandoned buffer is acquired storage nobody releases"
    );
}

/// A name the ledger has never seen reaches no storage, so reassigning it
/// creates none to abandon and leaves none on the floor. No backing is
/// minted to stand for "where it was", so the release
/// lists must not report it.
#[test]
fn test_repointing_a_name_never_seen_leaves_no_storage_on_the_floor() {
    let mut l = L::new();
    assert!(claim(&mut l, "c", Plan(1)).is_granted());
    let moved = l.repoint("z", "c");
    assert_eq!(moved.abandoned, None, "no storage was ever under `z`");
    assert_eq!(
        l.unproven().count(),
        0,
        "the placeholder backing is not storage"
    );
}

#[test]
fn test_an_abandoned_backing_keeps_its_shape_and_origin_when_read_by_its_id() {
    let mut l = L::new();
    assert!(claim(&mut l, "a", Plan(1)).is_granted());
    assert!(claim(&mut l, "c", Plan(2)).is_granted());
    let moved = l.repoint("a", "c");
    let abandoned = moved.abandoned.expect("the last name left the buffer");
    let state = l.state_of(abandoned);
    assert_eq!(
        state.plan().copied(),
        Some(Plan(1)),
        "the buffer's shape outlives its releaser"
    );
    assert_eq!(state.origin(), Some(Origin::Acquired));
}

#[test]
fn test_a_reassignment_after_a_retraction_hands_nothing_on_and_the_alias_claims_the_old_storage() {
    let mut l = L::new();
    assert!(claim(&mut l, "a", Plan(1)).is_granted());
    let _ = l.alias("b", "a");
    assert!(claim(&mut l, "c", Plan(2)).is_granted());
    assert!(l.withdraw(&"a"));
    let moved = l.repoint("a", "c");
    assert_eq!(
        moved.successor, None,
        "the retracted filing has nobody to pass to"
    );
    assert!(
        l.claim("b", Plan(3)).is_granted(),
        "the surviving alias takes the open release"
    );
}

#[test]
fn test_claims_name_the_successor_once_a_release_is_handed_on() {
    let mut l = L::new();
    assert!(claim(&mut l, "a", Plan(1)).is_granted());
    let _ = l.alias("b", "a");
    assert!(claim(&mut l, "c", Plan(2)).is_granted());
    let _ = l.repoint("a", "c");
    let seen: Vec<_> = l.claims().map(|(k, p)| (*k, p.0)).collect();
    assert_eq!(seen, vec![("b", 1), ("c", 2)]);
}

#[test]
fn test_a_handed_on_release_is_described_by_the_shape_of_its_storage() {
    let mut l = L::new();
    assert!(claim(&mut l, "a", Plan(1)).is_granted());
    let _ = l.alias("b", "a");
    assert!(claim(&mut l, "c", Plan(2)).is_granted());
    let moved = l.repoint("a", "c");
    assert_eq!(moved.successor, Some("b"));
    assert_eq!(
        l.plan(&"b"),
        Some(&Plan(1)),
        "b releases the buffer claimed with plan 1"
    );
    assert_eq!(
        l.plan(&"a"),
        Some(&Plan(2)),
        "a reads the joined buffer's shape"
    );
}

#[test]
fn test_an_alias_made_after_a_reassignment_joins_the_storage_now_reached() {
    let mut l = L::new();
    assert!(claim(&mut l, "a", Plan(1)).is_granted());
    assert!(claim(&mut l, "c", Plan(2)).is_granted());
    let _ = l.repoint("a", "c");
    let _ = l.alias("d", "a");
    assert_eq!(l.backing_of(&"d"), l.backing_of(&"c"));
    assert!(matches!(l.claim("d", Plan(3)), Claim::Held(_)));
}

// ── withholding against names and storage ────────────────────────────

#[test]
fn test_aliasing_a_filed_name_into_a_withheld_name_supersedes_the_filing() {
    let mut l: ReleaseLedger<&'static str, Plan, Why> = ReleaseLedger::new();
    assert!(claim(&mut l, "a", Plan(1)).is_granted());
    let _ = l.withhold("c", Why::MovedOut);
    let displaced = l.alias("a", "c");
    assert_eq!(displaced.superseded, Some("a"));
    assert!(
        l.is_withheld(&"a"),
        "a reaches storage somebody else releases"
    );
    assert!(l.is_empty());
}

#[test]
fn test_aliasing_two_withheld_names_keeps_the_reason_of_the_canonical_owner() {
    let mut l: ReleaseLedger<&'static str, Plan, Why> = ReleaseLedger::new();
    let _ = l.withhold("a", Why::Consumed);
    let _ = l.withhold("c", Why::MovedOut);
    let displaced = l.alias("a", "c");
    assert_eq!(displaced.superseded, None, "nothing was filed to drop");
    assert_eq!(
        l.withheld_reason(&"a"),
        Some(&Why::MovedOut),
        "c's answer stands"
    );
}

#[test]
fn test_a_second_withholding_of_one_name_keeps_the_reason_written_against_it_first() {
    let mut l: ReleaseLedger<&'static str, Plan, Why> = ReleaseLedger::new();
    let _ = l.withhold("a", Why::Consumed);
    let _ = l.withhold("a", Why::MovedOut);
    assert_eq!(l.withheld_reason_against(&"a"), Some(&Why::Consumed));
}

#[test]
fn test_withholding_and_aliasing_commute_on_the_observable_result() {
    let mut first: ReleaseLedger<&'static str, Plan, Why> = ReleaseLedger::new();
    let _ = claim(&mut first, "a", Plan(1));
    let _ = first.withhold("b", Why::Consumed);
    let _ = first.alias("a", "b");

    let mut second: ReleaseLedger<&'static str, Plan, Why> = ReleaseLedger::new();
    let _ = claim(&mut second, "a", Plan(1));
    let _ = second.alias("a", "b");
    let _ = second.withhold("b", Why::Consumed);

    for name in ["a", "b"] {
        assert_eq!(observe(&first, name), observe(&second, name), "for {name}");
    }
    assert_eq!(first.withheld_reason(&"a"), second.withheld_reason(&"a"));
}

// ── reads and verdicts ────────────────────────────────────────────────

#[test]
fn test_holds_release_is_false_for_a_name_never_seen_or_never_filed() {
    let mut l = L::new();
    l.declare("open");
    assert!(!l.holds_release(&"ghost"));
    assert!(!l.holds_release(&"open"));
    assert_eq!(l.holder(&"open"), None);
}

#[test]
fn test_only_a_granted_verdict_reports_a_filing_through_granted() {
    let mut l: ReleaseLedger<&'static str, Plan, Why> = ReleaseLedger::new();
    l.originate("a", Origin::Acquired);
    let granted = l.claim("a", Plan(1));
    let held = l.claim("a", Plan(2));
    let _ = l.withhold("w", Why::Consumed);
    let withheld = l.claim("w", Plan(3));
    l.declare("u");
    let unproven = l.claim("u", Plan(4));
    assert_eq!(granted.granted(), Some(BackingId(0)));
    assert_eq!(
        held.granted(),
        None,
        "a refused claim files nothing to report"
    );
    assert_eq!(withheld.granted(), None);
    assert_eq!(unproven.granted(), None);
    assert_eq!(
        held.backing(),
        BackingId(0),
        "every verdict names the backing it was about"
    );
}

#[test]
fn test_a_second_origin_for_one_backing_keeps_the_first_answer() {
    let mut l = L::new();
    l.originate("a", Origin::Held);
    l.originate("a", Origin::Acquired);
    assert_eq!(l.origin(&"a"), Some(Origin::Held));
}

#[test]
fn test_resolve_answers_an_id_handed_out_before_a_merge_with_the_merged_backing() {
    // A side table keyed by the id `b` had when it was declared must still
    // find `b`'s storage once `b` became a name of `a`'s.
    let mut l = L::new();
    let a = l.declare("a");
    let b = l.declare("b");
    let _ = l.alias("b", "a");
    assert_ne!(b, a, "the merge left `b`'s first id behind");
    assert_eq!(l.resolve(b), a);
    assert_eq!(l.resolve(a), a, "a root resolves to itself");
    assert_eq!(l.backing_of(&"b"), Some(l.resolve(b)));
}

#[test]
fn test_names_reaching_follows_an_alias_and_drops_a_rebound_name() {
    // `let b = a;` then `a = new ..;`: the old value is `b`'s alone, and the
    // new one `a`'s alone.
    let mut l = L::new();
    l.declare("a");
    let _ = l.alias("b", "a");
    assert_eq!(l.names_reaching(&"a"), ["a", "b"]);
    assert_eq!(l.names_reaching(&"b"), ["a", "b"]);
    let _ = l.rebind("a");
    assert_eq!(l.names_reaching(&"a"), ["a"]);
    assert_eq!(l.names_reaching(&"b"), ["b"]);
    assert!(l.names_reaching(&"never").is_empty());
}

// ── properties over every order of the operations ────────────────────

#[test]
fn prop_a_withholding_is_final_under_every_order_of_the_operations_that_touch_it() {
    #[derive(Clone, Copy, Debug)]
    enum Op {
        Originate(&'static str),
        Claim(&'static str),
        Alias(&'static str, &'static str),
        Withhold(&'static str),
    }
    let ops = [
        Op::Originate("a"),
        Op::Claim("a"),
        Op::Alias("b", "a"),
        Op::Withhold("a"),
    ];
    let n = ops.len();
    let mut grants = 0usize;
    for code in 0..24usize {
        let mut pool: Vec<Op> = ops.to_vec();
        let mut order = Vec::with_capacity(n);
        let mut rest = code;
        for slot in (1..=n).rev() {
            let pick = rest % slot;
            rest /= slot;
            order.push(pool.remove(pick));
        }
        let mut l: ReleaseLedger<&'static str, Plan, Why> = ReleaseLedger::new();
        for (i, op) in order.iter().enumerate() {
            match *op {
                Op::Originate(k) => {
                    l.originate(k, Origin::Acquired);
                }
                Op::Claim(k) => {
                    grants += usize::from(l.claim(k, Plan(i as u8)).is_granted());
                }
                Op::Alias(k, of) => {
                    let _ = l.alias(k, of);
                }
                Op::Withhold(k) => {
                    let _ = l.withhold(k, Why::Consumed);
                }
            }
        }
        assert_eq!(
            l.len(),
            0,
            "a withheld storage keeps no filing, for order {order:?}"
        );
        assert!(l.is_withheld(&"a"), "for order {order:?}");
        assert!(
            l.is_withheld(&"b"),
            "an alias of withheld storage is withheld, for order {order:?}"
        );
        assert_eq!(l.holder(&"a"), None, "for order {order:?}");
        assert_eq!(l.holder(&"b"), None, "for order {order:?}");
    }
    assert!(
        grants > 0,
        "no ordering ever filed a release, so the withholding removed nothing"
    );
}

#[test]
fn prop_a_grant_is_always_preceded_by_its_origin_at_the_moment_it_is_made() {
    #[derive(Clone, Copy, Debug)]
    enum Op {
        Originate(&'static str),
        Claim(&'static str),
        Alias(&'static str, &'static str),
    }
    let ops = [
        Op::Originate("a"),
        Op::Claim("a"),
        Op::Alias("b", "a"),
        Op::Claim("b"),
    ];
    let n = ops.len();
    let mut grants = 0usize;
    let mut refusals = 0usize;
    for code in 0..24usize {
        let mut pool: Vec<Op> = ops.to_vec();
        let mut order = Vec::with_capacity(n);
        let mut rest = code;
        for slot in (1..=n).rev() {
            let pick = rest % slot;
            rest /= slot;
            order.push(pool.remove(pick));
        }
        let mut l = L::new();
        let mut granted_here = 0usize;
        for (i, op) in order.iter().enumerate() {
            match *op {
                Op::Originate(k) => {
                    l.originate(k, Origin::Acquired);
                }
                Op::Claim(k) => {
                    let verdict = l.claim(k, Plan(i as u8));
                    if verdict.is_granted() {
                        granted_here += 1;
                        assert!(
                            l.origin(&k).is_some(),
                            "a release was granted with no origin behind it, for order {order:?}"
                        );
                    }
                    refusals += usize::from(matches!(verdict, Claim::Unproven(_)));
                }
                Op::Alias(k, of) => {
                    let _ = l.alias(k, of);
                }
            }
        }
        assert!(
            granted_here <= 1,
            "two releases granted on one backing, for order {order:?}"
        );
        grants += granted_here;
    }
    assert!(grants > 0, "no ordering ever granted a release");
    assert!(refusals > 0, "no ordering ever met the origin gate");
}
