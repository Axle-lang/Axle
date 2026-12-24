//! Which storages a loop mixes, and that the ones it leaves alone are released
//! once whatever the turn and the exit.

use std::collections::HashSet;

use super::exchange::StoredName;
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Buffer;

type Ledger = ReleaseLedger<&'static str, Buffer>;
type Store = (&'static str, &'static str);

/// `a`, `b` and `c` own a buffer each, and `t` is a second name of `a`'s.
fn head() -> Ledger {
    let mut ledger = Ledger::new();
    for owner in ["a", "b", "c"] {
        ledger.originate(owner, Origin::Acquired);
        assert!(ledger.claim(owner, Buffer).is_granted());
    }
    let _ = ledger.alias("t", "a");
    ledger
}

fn run(stores: &[Store]) -> Vec<StoredName<&'static str>> {
    stores
        .iter()
        .map(|(name, of)| StoredName {
            name: *name,
            of: *of,
        })
        .collect()
}

/// The owners the turns of `runs` mix.
fn mixed(ledger: &Ledger, runs: &[&[Store]]) -> Vec<&'static str> {
    let runs: Vec<_> = runs.iter().map(|stores| run(stores)).collect();
    let mixed = ledger.owners_mixed_by_turns(&runs);
    mixed.into_iter().map(|mixed| mixed.owner).collect()
}

/// The owners `owner` may hold the storage of, after a turn of `stores`.
fn may_hold(owner: &str, stores: &[Store]) -> Vec<&'static str> {
    let mixed = head().owners_mixed_by_turns(&[run(stores)]);
    let mut held: Vec<&str> = mixed
        .into_iter()
        .filter(|mixed| mixed.owner == owner)
        .flat_map(|mixed| mixed.may_hold)
        .collect();
    held.sort_unstable();
    held
}

/// `b` is no mixed owner, and still loses its storage when `a` leaves with it.
#[test]
fn test_turns_a_copy_may_hold_the_storage_of_the_owner_it_reads() {
    assert_eq!(may_hold("a", &[("a", "b")]), ["b"]);
    assert!(may_hold("b", &[("a", "b")]).is_empty());
}

#[test]
fn test_turns_a_chain_may_hold_every_storage_behind_it() {
    assert_eq!(may_hold("a", &[("a", "b"), ("b", "c")]), ["b", "c"]);
}

#[test]
fn test_turns_an_owner_that_owes_nothing_is_not_said_to_be_held() {
    let mut ledger = head();
    let _ = ledger.withhold("b", ());
    let mixed = ledger.owners_mixed_by_turns(&[run(&[("a", "b")])]);
    assert!(mixed.iter().all(|mixed| mixed.may_hold.is_empty()));
    assert_eq!(mixed.len(), 1);
}

/// `b` holds its own storage on every turn; `a` holds `b`'s from the second on.
#[test]
fn test_turns_a_copy_mixes_the_owner_it_writes() {
    assert_eq!(mixed(&head(), &[&[("a", "b")]]), ["a"]);
}

#[test]
fn test_turns_a_chain_of_copies_mixes_every_owner_it_writes() {
    assert_eq!(mixed(&head(), &[&[("a", "b"), ("b", "c")]]), ["a", "b"]);
}

#[test]
fn test_turns_a_copy_written_twice_names_its_owner_once() {
    assert_eq!(mixed(&head(), &[&[("a", "b")], &[("a", "c")]]), ["a"]);
}

#[test]
fn test_turns_two_unrelated_copies_mix_both_owners() {
    let mut ledger = head();
    ledger.originate("d", Origin::Acquired);
    assert!(ledger.claim("d", Buffer).is_granted());
    assert_eq!(mixed(&ledger, &[&[("a", "b")], &[("c", "d")]]), ["a", "c"]);
}

#[test]
fn test_turns_a_swap_through_a_name_of_the_turn_mixes_nothing() {
    let swap: &[Store] = &[("inside", "a"), ("a", "b"), ("b", "inside")];
    assert!(mixed(&head(), &[swap]).is_empty());
}

#[test]
fn test_turns_a_rotation_mixes_nothing() {
    let rotation: &[Store] = &[("inside", "a"), ("a", "b"), ("b", "c"), ("c", "inside")];
    assert!(mixed(&head(), &[rotation]).is_empty());
}

/// `t` reads what `a` held ahead of the loop: on the second turn that is `b`'s.
#[test]
fn test_turns_a_swap_through_a_name_read_ahead_of_the_loop_mixes_both() {
    assert_eq!(mixed(&head(), &[&[("a", "b"), ("b", "t")]]), ["a", "b"]);
}

#[test]
fn test_turns_a_swap_with_something_between_its_stores_mixes_both() {
    let parted: &[&[Store]] = &[&[("inside", "a")], &[("a", "b")], &[("b", "inside")]];
    assert_eq!(mixed(&head(), parted), ["a", "b"]);
}

/// `b` and `c` trade, and `a = b` reads whichever of the two storages `b` holds.
#[test]
fn test_turns_a_trade_carries_what_a_copy_mixed() {
    let swap: &[Store] = &[("inside", "b"), ("b", "c"), ("c", "inside")];
    assert_eq!(mixed(&head(), &[&[("a", "b")], swap]), ["a", "b", "c"]);
    assert_eq!(mixed(&head(), &[swap, &[("a", "b")]]), ["b", "c", "a"]);
}

#[test]
fn test_turns_a_name_bound_on_each_turn_mixes_nothing() {
    assert!(mixed(&head(), &[&[("inside", "a"), ("inside", "b")]]).is_empty());
    assert!(mixed(&head(), &[&[("a", "inside")]]).is_empty());
}

#[test]
fn test_turns_two_owners_given_one_value_of_the_turn_are_mixed() {
    assert_eq!(
        mixed(&head(), &[&[("a", "inside"), ("b", "inside")]]),
        ["a", "b"]
    );
}

#[test]
fn test_turns_storage_released_elsewhere_still_mixes_the_owner_that_takes_it() {
    let mut ledger = head();
    let _ = ledger.withhold("b", ());
    assert_eq!(mixed(&ledger, &[&[("a", "b")]]), ["a"]);
}

#[test]
fn test_turns_a_name_owing_no_release_is_not_named() {
    let mut ledger = head();
    let _ = ledger.withhold("a", ());
    assert!(mixed(&ledger, &[&[("a", "b")]]).is_empty());
    assert!(mixed(&head(), &[&[("t", "b")]]).is_empty());
}

#[test]
fn test_turns_no_store_or_a_store_onto_itself_mixes_nothing() {
    assert!(mixed(&head(), &[]).is_empty());
    assert!(mixed(&head(), &[&[]]).is_empty());
    assert!(mixed(&head(), &[&[("a", "a")], &[("t", "a")]]).is_empty());
}

#[test]
fn test_turns_leave_the_ledger_as_it_was() {
    let ledger = head();
    let _ = ledger.owners_mixed_by_turns(&[run(&[("a", "b"), ("b", "c")])]);
    for owner in ["a", "b", "c"] {
        assert!(ledger.holds_release(&owner));
    }
    assert_eq!(ledger.holder(&"t"), Some(&"a"));
}

/// Plain addresses, one per name: what the program does while the ledger reads
/// the body once.
#[derive(Clone)]
struct Machine {
    holds: Vec<(&'static str, usize)>,
}

impl Machine {
    fn at_the_head(ledger: &Ledger) -> Self {
        let holds = ["a", "b", "c", "t"]
            .into_iter()
            .filter_map(|name| Some((name, ledger.backing_of(&name)?.index())))
            .collect();
        Self { holds }
    }

    fn read(&self, name: &str) -> Option<usize> {
        self.holds
            .iter()
            .find(|(held_by, _)| *held_by == name)
            .map(|(_, storage)| *storage)
    }

    /// `false` when the store reads a name nothing bound.
    fn store(&mut self, (name, of): Store) -> bool {
        let Some(storage) = self.read(of) else {
            return false;
        };
        self.holds.retain(|(held_by, _)| *held_by != name);
        self.holds.push((name, storage));
        true
    }
}

/// What an exit written ahead of each store releases, as the one reading of the
/// body files it once `held_apart` hold nothing; `None` inside an exchange, where
/// no exit can be written.
fn releases_ahead_of_each_store(
    body: &[Store],
    held_apart: &HashSet<&'static str>,
) -> Vec<Option<Vec<&'static str>>> {
    let mut ledger = head();
    for owner in held_apart {
        assert!(ledger.withdraw(owner));
    }
    let stores = run(body);
    let mut releases = Vec::new();
    let mut at = 0;
    while at < stores.len() {
        releases.push(Some(ledger.claims().map(|(owner, _)| *owner).collect()));
        let length = match ledger.settle_leading_exchange(&stores[at..]) {
            Some(length) => length,
            None => {
                let StoredName { name, of } = stores[at];
                let _ = ledger.repoint(name, of);
                1
            }
        };
        releases.extend((1..length).map(|_| None));
        at += length;
    }
    releases
}

/// Every body of up to three stores, played for several turns. The names are three
/// owners, a second name read ahead of the loop and a name of the turn.
///
/// An exit releases what each owner left alone holds at that point, and what each
/// mixed owner held ahead of the loop: no storage is in that list twice.
#[test]
fn test_turns_every_short_body_releases_each_storage_once() {
    const NAMES: [&str; 5] = ["a", "b", "c", "t", "inside"];
    const LONGEST: u32 = 3;
    const TURNS: usize = 4;
    let stores: Vec<Store> = NAMES
        .iter()
        .flat_map(|name| NAMES.iter().map(move |of| (*name, *of)))
        .collect();
    let (mut left_alone, mut held) = (0, 0);
    for length in 1..=LONGEST {
        for code in 0..stores.len().pow(length) {
            let body: Vec<Store> = (0..length)
                .map(|digit| stores[code / stores.len().pow(digit) % stores.len()])
                .collect();
            let ledger = head();
            let mixed_owners: HashSet<&str> = mixed(&ledger, &[&body]).into_iter().collect();
            match mixed_owners.is_empty() {
                true => left_alone += 1,
                false => held += 1,
            }
            let held_apart: Vec<usize> = mixed_owners
                .iter()
                .filter_map(|owner| ledger.backing_of(owner))
                .map(|storage| storage.index())
                .collect();
            let releases = releases_ahead_of_each_store(&body, &mixed_owners);
            let mut machine = Machine::at_the_head(&ledger);
            'turns: for turn in 0..TURNS {
                machine.holds.retain(|(name, _)| *name != "inside");
                for (store, released) in body.iter().zip(&releases) {
                    let owners = released
                        .iter()
                        .flatten()
                        .filter(|owner| !mixed_owners.contains(*owner));
                    let freed: Vec<usize> = owners
                        .filter_map(|owner| machine.read(owner))
                        .chain(held_apart.iter().copied())
                        .collect();
                    let once: HashSet<usize> = freed.iter().copied().collect();
                    assert_eq!(
                        once.len(),
                        freed.len(),
                        "{body:?}, turn {turn}, at {store:?}"
                    );
                    if !machine.store(*store) {
                        break 'turns;
                    }
                }
            }
        }
    }
    assert!(left_alone > 0 && held > 0, "the sweep meets both answers");
}
