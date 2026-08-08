//! Set-growth fixpoints whose termination and cost do not depend on the
//! caller's discipline.
//!
//! # Role
//!
//! Two shapes recur: a taint that flows along edges, and a membership predicate
//! over a whole set. The unbounded spellings of both make the caller responsible
//! for something the engine could own — [`propagate_bounded`] takes the universe
//! so an invented id cannot extend the frontier, and [`grow_worklist`] takes the
//! dependency edges so a candidate is re-tested when something it rests on
//! enters, instead of every candidate being re-tested every round.
//!
//! Language-agnostic (L0, R-09): ids are bare `u32`, the relations are closures.

use std::collections::{HashMap, HashSet, VecDeque};

/// Reachability from `seeds` over a **bounded** universe: the ids are
/// `0..universe`, and anything `successors` yields outside that range is
/// dropped rather than followed.
///
/// Returns a mask of length `universe`; `mask[i]` is `true` when `i` is
/// reachable from a seed.
///
/// # Termination
/// Each id is enqueued at most once, so `successors` is called at most
/// `universe` times and the whole run is `O(universe + edges)` — whatever
/// `successors` returns. An unbounded propagation, by contrast, runs forever
/// against a relation that keeps minting fresh ids, and no caller-side
/// discipline is visible from inside the engine.
///
/// # Which way dropping an id runs
/// An out-of-universe id names nothing the caller can act on, so dropping it can
/// only make the result **smaller**. For a taint whose purpose is to reject
/// (`may_throw`, "is on a call cycle"), a smaller set is the anti-conservative
/// direction: it protects against a runaway propagation, not against a caller
/// that mis-numbered its graph. Building the universe to cover every id the
/// relation can name stays the caller's job.
pub fn propagate_bounded<F, I>(
    universe: usize,
    seeds: impl IntoIterator<Item = u32>,
    mut successors: F,
) -> Vec<bool>
where
    F: FnMut(u32) -> I,
    I: IntoIterator<Item = u32>,
{
    /// Mark `id` and enqueue it, unless it is already marked or names nothing.
    fn admit(id: u32, mask: &mut [bool], work: &mut VecDeque<u32>) {
        match mask.get_mut(id as usize) {
            Some(slot) if !*slot => {
                *slot = true;
                work.push_back(id);
            }
            _ => {}
        }
    }

    let mut mask = vec![false; universe];
    let mut work: VecDeque<u32> = VecDeque::new();
    for s in seeds {
        admit(s, &mut mask, &mut work);
    }
    while let Some(n) = work.pop_front() {
        for m in successors(n) {
            admit(m, &mut mask, &mut work);
        }
    }
    mask
}

/// The least set of `candidates` closed under `admits`, driven by the
/// dependency edges the caller declares instead of by rescanning.
///
/// `depends_on(c)` names the candidates whose membership `admits(c, ..)` can
/// look at. When one of them enters the set, `c` is re-tested; otherwise it is
/// not. Each candidate enters at most once and each dependency edge triggers at
/// most one re-test, so `admits` is called `O(candidates + edges)` times against
/// the `O(candidates²)` of a rescanning loop — and `admits` is typically the
/// expensive part, since it is where the caller inspects its own structure.
///
/// # Which way an under-declared dependency runs
/// A candidate whose `depends_on` omits an edge is never re-tested when that
/// edge's target enters, so it can be left **out** of the set that a rescanning
/// loop would have included. For a taint that exists to reject, that is the
/// anti-conservative direction. `depends_on` must therefore over-declare:
/// naming a candidate that is not really depended on costs one wasted re-test,
/// naming one too few costs a fact.
pub fn grow_worklist<D, A, I>(candidates: &[u32], depends_on: D, mut admits: A) -> HashSet<u32>
where
    D: Fn(u32) -> I,
    I: IntoIterator<Item = u32>,
    A: FnMut(u32, &HashSet<u32>) -> bool,
{
    // Reverse the declared dependencies once: "who must be re-tested when `d`
    // enters" is the direction the worklist reads, and deriving it per insertion
    // would restore the quadratic scan this exists to remove.
    let mut dependents: HashMap<u32, Vec<u32>> = HashMap::new();
    for &c in candidates {
        for d in depends_on(c) {
            dependents.entry(d).or_default().push(c);
        }
    }

    let mut set: HashSet<u32> = HashSet::new();
    let mut work: VecDeque<u32> = candidates.iter().copied().collect();
    while let Some(c) = work.pop_front() {
        if set.contains(&c) || !admits(c, &set) {
            continue;
        }
        set.insert(c);
        for &dep in dependents.get(&c).into_iter().flatten() {
            if !set.contains(&dep) {
                work.push_back(dep);
            }
        }
    }
    set
}
