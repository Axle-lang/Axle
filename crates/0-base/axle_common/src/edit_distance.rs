//! Levenshtein distance and the rule that turns it into a "did you mean" —
//! one copy, so the compiler and the language server propose the same name.

use std::mem;

/// The widest edit distance at which a known name is still offered as the fix
/// for an unknown one: past it a suggestion is a guess, and a wrong guess costs
/// more trust than none.
pub const MAX_TYPO_DISTANCE: usize = 3;

/// The number of single-`char` insertions, deletions and substitutions that
/// turn `a` into `b`.
pub fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let (n, m) = (a.len(), b.len());
    if n == 0 {
        return m;
    }
    if m == 0 {
        return n;
    }
    let mut prev: Vec<usize> = (0..=m).collect();
    let mut curr: Vec<usize> = vec![0; m + 1];
    for (i, &ca) in a.iter().enumerate() {
        let i = i + 1;
        curr[0] = i;
        for (j, &cb) in b.iter().enumerate() {
            let j = j + 1;
            let cost = usize::from(ca != cb);
            curr[j] = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
        }
        mem::swap(&mut prev, &mut curr);
    }
    prev[m]
}

/// The distance from `name` to `candidate` when the candidate reads as a typo
/// of it, else `None`. Within [`MAX_TYPO_DISTANCE`], and
/// under half the candidate's length: on a short name the ceiling alone
/// accepts an edit that changes most of the word (`@test` is two edits from
/// `@float(fast)`).
pub fn typo_distance(name: &str, candidate: &str) -> Option<usize> {
    let distance = levenshtein(name, candidate);
    (distance <= MAX_TYPO_DISTANCE && distance * 2 < candidate.chars().count()).then_some(distance)
}

/// The candidate [`typo_distance`] puts nearest to `name`, the first of a tie.
pub fn closest<'a>(name: &str, candidates: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    candidates
        .into_iter()
        .filter_map(|candidate| Some((candidate, typo_distance(name, candidate)?)))
        .min_by_key(|&(_, distance)| distance)
        .map(|(candidate, _)| candidate)
}

/// The shortest name [`intended`] completes: one letter begins too many names.
const MIN_COMPLETED_LENGTH: usize = 2;

/// The candidate the author of `name` meant: the [`closest`] one, else the
/// shortest that `name` begins, as `len` begins `length`.
pub fn intended<'a>(name: &str, candidates: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let candidates: Vec<&'a str> = candidates.into_iter().collect();
    closest(name, candidates.iter().copied()).or_else(|| {
        candidates
            .into_iter()
            .filter(|candidate| name.len() >= MIN_COMPLETED_LENGTH && candidate.starts_with(name))
            .min_by_key(|candidate| candidate.len())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_levenshtein_identical_names_are_zero_apart() {
        assert_eq!(levenshtein("fast", "fast"), 0);
    }

    #[test]
    fn test_levenshtein_counts_each_edit_once() {
        assert_eq!(levenshtein("fastmath", "fast"), 4);
        assert_eq!(levenshtein("strcit", "strict"), 2);
        assert_eq!(levenshtein("", "abc"), 3);
        assert_eq!(levenshtein("abc", ""), 3);
    }

    #[test]
    fn test_typo_distance_accepts_a_one_letter_slip() {
        assert_eq!(typo_distance("fastt", "fast"), Some(1));
    }

    /// Two edits is within the ceiling but half of `fast`.
    #[test]
    fn test_typo_distance_refuses_an_edit_that_rewrites_most_of_a_short_name() {
        assert_eq!(typo_distance("test", "fast"), None);
    }

    #[test]
    fn test_intended_completes_a_shortened_name() {
        assert_eq!(intended("len", ["isEmpty", "length"]), Some("length"));
        assert_eq!(intended("l", ["isEmpty", "length"]), None);
    }

    #[test]
    fn test_intended_prefers_a_typo_to_a_completion() {
        assert_eq!(intended("strin", ["stringify", "string"]), Some("string"));
    }

    #[test]
    fn test_closest_picks_the_nearest_plausible_candidate() {
        assert_eq!(closest("strcit", ["fast", "strict"]), Some("strict"));
        assert_eq!(closest("completely_unrelated", ["fast", "strict"]), None);
    }
}
