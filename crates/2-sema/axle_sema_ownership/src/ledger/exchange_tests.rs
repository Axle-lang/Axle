//! What a run of stores must be for its owners to have traded places, and that
//! a refusal leaves the ledger untouched.

use super::super::backing::BackingId;
use super::exchange::Exchange;
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Plan {
    Buffer,
    Object,
}

type Ledger = ReleaseLedger<&'static str, Plan>;
type Run<'a> = &'a [(&'static str, &'static str)];

/// A ledger where each of `owners` holds the release of its own storage.
fn owned_by(owners: &[&'static str]) -> Ledger {
    let mut ledger = Ledger::new();
    for owner in owners {
        ledger.originate(owner, Origin::Acquired);
        assert!(ledger.claim(owner, Plan::Buffer).is_granted());
    }
    ledger
}

fn exchange(ledger: &mut Ledger, run: Run) -> Exchange {
    let run: Vec<_> = run
        .iter()
        .map(|(name, of)| StoredName {
            name: *name,
            of: *of,
        })
        .collect();
    ledger.exchange(&run)
}

/// The backing each of `names` reaches, and whether it holds its release.
fn picture(ledger: &Ledger, names: &[&'static str]) -> Vec<(Option<BackingId>, bool)> {
    names
        .iter()
        .map(|name| (ledger.backing_of(name), ledger.holds_release(name)))
        .collect()
}

fn assert_refused(ledger: &mut Ledger, run: Run, names: &[&'static str], why: &str) {
    let before = picture(ledger, names);
    assert_eq!(exchange(ledger, run), Exchange::Refused, "{why}");
    assert_eq!(picture(ledger, names), before, "a refusal changes nothing");
}

#[test]
fn test_exchange_swap_leaves_each_owner_the_release_of_what_it_holds() {
    let mut ledger = owned_by(&["a", "b"]);
    let _ = ledger.alias("t", "a");
    let (was_a, was_b) = (ledger.backing_of(&"a"), ledger.backing_of(&"b"));

    let verdict = exchange(&mut ledger, &[("a", "b"), ("b", "t")]);

    assert_eq!(verdict, Exchange::Settled);
    assert_eq!(ledger.backing_of(&"a"), was_b);
    assert_eq!(ledger.backing_of(&"b"), was_a);
    assert!(ledger.holds_release(&"a") && ledger.holds_release(&"b"));
    assert_eq!(ledger.holder(&"t"), Some(&"b"), "`t` names what `b` took");
    assert_eq!(ledger.len(), 2);
}

#[test]
fn test_exchange_through_a_temporary_written_by_the_run_settles() {
    let mut ledger = owned_by(&["a", "b"]);
    let _ = ledger.alias("t", "b");
    let verdict = exchange(&mut ledger, &[("t", "a"), ("a", "b"), ("b", "t")]);
    assert_eq!(verdict, Exchange::Settled);
    assert_eq!(ledger.holder(&"t"), Some(&"b"));
}

#[test]
fn test_exchange_rotation_of_four_owners_settles() {
    let owners = ["a", "b", "c", "d"];
    let mut ledger = owned_by(&owners);
    let _ = ledger.alias("t", "a");
    let before: Vec<_> = owners.iter().map(|n| ledger.backing_of(n)).collect();
    let verdict = exchange(
        &mut ledger,
        &[("a", "b"), ("b", "c"), ("c", "d"), ("d", "t")],
    );
    assert_eq!(verdict, Exchange::Settled);
    let after: Vec<_> = owners.iter().map(|n| ledger.backing_of(n)).collect();
    assert_eq!(after, [before[1], before[2], before[3], before[0]]);
    assert!(owners.iter().all(|owner| ledger.holds_release(owner)));
}

/// A loop body walks the same run again on its next turn: it must prove there
/// from the state it left.
#[test]
fn test_exchange_repeated_returns_every_owner_to_its_storage() {
    let mut ledger = owned_by(&["a", "b"]);
    let _ = ledger.alias("t", "a");
    let before = picture(&ledger, &["a", "b"]);
    let swap: Run = &[("t", "a"), ("a", "b"), ("b", "t")];
    assert_eq!(exchange(&mut ledger, swap), Exchange::Settled);
    assert_eq!(exchange(&mut ledger, swap), Exchange::Settled);
    assert_eq!(picture(&ledger, &["a", "b"]), before);
}

#[test]
fn test_exchange_a_second_name_keeps_the_storage_it_read() {
    let mut ledger = owned_by(&["a", "b"]);
    let _ = ledger.alias("t", "a");
    let _ = ledger.alias("reader", "b");
    let read = ledger.backing_of(&"reader");
    assert_eq!(
        exchange(&mut ledger, &[("a", "b"), ("b", "t")]),
        Exchange::Settled
    );
    assert_eq!(ledger.backing_of(&"reader"), read);
    assert_eq!(ledger.holder(&"reader"), Some(&"a"));
}

#[test]
fn test_exchange_copy_without_the_way_back_is_refused() {
    let mut ledger = owned_by(&["a", "b"]);
    let _ = ledger.alias("t", "a");
    let names = ["a", "b", "t"];
    assert_refused(&mut ledger, &[("a", "b")], &names, "both end on one buffer");
    assert_refused(
        &mut ledger,
        &[("a", "b"), ("b", "a")],
        &names,
        "the second store reads what the first wrote",
    );
}

#[test]
fn test_exchange_storage_from_outside_the_run_is_refused() {
    let mut ledger = owned_by(&["a", "b", "c"]);
    let _ = ledger.alias("t", "a");
    assert_refused(
        &mut ledger,
        &[("a", "c"), ("b", "t")],
        &["a", "b", "c", "t"],
        "`a` ends on a buffer `c` still holds, and `b`'s is lost",
    );
}

#[test]
fn test_exchange_owners_released_differently_is_refused() {
    let mut ledger = owned_by(&["a"]);
    ledger.originate("b", Origin::Acquired);
    assert!(ledger.claim("b", Plan::Object).is_granted());
    let _ = ledger.alias("t", "a");
    assert_refused(
        &mut ledger,
        &[("a", "b"), ("b", "t")],
        &["a", "b", "t"],
        "a name releases in the shape it was filed with",
    );
}

#[test]
fn test_exchange_with_a_withheld_owner_is_refused() {
    let mut ledger = owned_by(&["a", "b"]);
    let _ = ledger.alias("t", "a");
    let _ = ledger.withhold("b", ());
    assert_refused(
        &mut ledger,
        &[("a", "b"), ("b", "t")],
        &["a", "b", "t"],
        "somebody else releases what `b` holds",
    );
}

#[test]
fn test_exchange_overwriting_storage_nobody_accounts_for_is_refused() {
    let mut ledger = owned_by(&["a", "b"]);
    ledger.originate("t", Origin::Acquired);
    assert_refused(
        &mut ledger,
        &[("t", "a"), ("a", "b"), ("b", "t")],
        &["a", "b", "t"],
        "`t` holds a buffer of its own that the run would lose",
    );
}

#[test]
fn test_exchange_unknown_name_or_empty_run_is_refused() {
    let mut ledger = owned_by(&["a", "b"]);
    assert_refused(&mut ledger, &[], &["a", "b"], "nothing is traded");
    assert_refused(
        &mut ledger,
        &[("a", "b"), ("b", "stranger")],
        &["a", "b", "stranger"],
        "a name the ledger never saw",
    );
}

/// Every run of up to four stores over two owners and a second name, played
/// against a machine that moves plain addresses: a settled run leaves the owners
/// on distinct storage and the ledger agreeing with the machine on every name.
#[test]
fn test_exchange_every_short_run_agrees_with_the_machine() {
    const NAMES: [&str; 3] = ["a", "b", "t"];
    const LONGEST: u32 = 4;
    let stores: Vec<_> = NAMES
        .iter()
        .flat_map(|name| NAMES.iter().map(move |of| (*name, *of)))
        .collect();
    let mut settled = 0;
    for length in 1..=LONGEST {
        for code in 0..stores.len().pow(length) {
            let run: Vec<_> = (0..length)
                .map(|digit| stores[code / stores.len().pow(digit) % stores.len()])
                .collect();
            let mut ledger = owned_by(&["a", "b"]);
            let _ = ledger.alias("t", "a");
            let mut machine: Vec<_> = NAMES.iter().map(|n| ledger.backing_of(n)).collect();
            let slot = |name| {
                NAMES
                    .iter()
                    .position(|n| *n == name)
                    .expect("a listed name")
            };
            for (name, of) in &run {
                machine[slot(*name)] = machine[slot(*of)];
            }
            if exchange(&mut ledger, &run) == Exchange::Refused {
                continue;
            }
            settled += 1;
            let ledgered: Vec<_> = NAMES.iter().map(|n| ledger.backing_of(n)).collect();
            assert_eq!(ledgered, machine, "{run:?}");
            assert_ne!(machine[0], machine[1], "{run:?}");
            assert!(ledger.holds_release(&"a") && ledger.holds_release(&"b"));
        }
    }
    assert!(settled > 0, "the sweep settles at least the plain swap");
}
