//! The hot functions, reduced from folded stacks.
//!
//! Entry: inferno's folded form — one line per distinct stack,
//! `root;middle;leaf <count>`. Exit: the leaves ordered by how much of the
//! run was spent *in them* rather than beneath them.
//!
//! # Self time, not total
//!
//! The leaf of a folded stack is the frame that was executing when the sample
//! was taken, so summing by leaf gives self time. That is the number that
//! answers "what should I make faster": a caller with a large total and a
//! small self is not where the work is, it is where the work was asked for.
//! The flamegraph beside this shows the other reading.
//!
//! # Names are left as the linker spells them
//!
//! A symbol arrives mangled (`__axle_stdlib_text___txtFormatDecimal`) and
//! this does not unfold it. Not an oversight: the prefixes are
//! `axle_common::abi`'s, and this crate has **no Axle internal dependency**
//! by design — `axle_cli` invokes it, never the reverse. Presenting a name is
//! the caller's job, and the caller is the one place that already knows the
//! spelling rules.

use std::collections::HashMap;

use serde::Serialize;

/// One function, with the share of samples that landed in it.
#[derive(Debug, Clone, Serialize)]
pub struct HotFunction {
    pub name: String,
    pub self_samples: u64,
    pub percent: f64,
}

/// Total samples in the folded input, and the leaves ordered by self time.
#[derive(Debug, Clone, Default)]
pub struct HotList {
    pub total_samples: u64,
    pub functions: Vec<HotFunction>,
}

/// Reduce folded stacks to their leaves.
///
/// A malformed line — no count, or no frame — is skipped rather than
/// refused: the input comes from another tool's output, and one unreadable
/// line is not a reason to lose the rest of a profile.
pub fn hot_functions(folded: &str, limit: usize) -> HotList {
    let mut per_leaf: HashMap<&str, u64> = HashMap::new();
    let mut total = 0u64;
    for line in folded.lines() {
        let Some((stack, count)) = line.rsplit_once(' ') else {
            continue;
        };
        let Ok(count) = count.trim().parse::<u64>() else {
            continue;
        };
        let leaf = stack.rsplit(';').next().unwrap_or(stack).trim();
        if leaf.is_empty() {
            continue;
        }
        *per_leaf.entry(leaf).or_insert(0) += count;
        total += count;
    }

    let mut functions: Vec<HotFunction> = per_leaf
        .into_iter()
        .map(|(name, self_samples)| HotFunction {
            name: name.to_string(),
            self_samples,
            percent: if total == 0 {
                0.0
            } else {
                self_samples as f64 * 100.0 / total as f64
            },
        })
        .collect();
    // By samples, then by name: two functions with the same count must not
    // swap places between runs, or a diff of two reports is noise.
    functions.sort_by(|a, b| {
        b.self_samples
            .cmp(&a.self_samples)
            .then_with(|| a.name.cmp(&b.name))
    });
    functions.truncate(limit);

    HotList {
        total_samples: total,
        functions,
    }
}

#[cfg(test)]
mod tests {
    use super::hot_functions;

    #[test]
    fn test_hot_functions_sums_by_leaf() {
        let folded = "main;a;work 30\nmain;b;work 20\nmain;idle 10\n";
        let hot = hot_functions(folded, 10);
        assert_eq!(hot.total_samples, 60);
        assert_eq!(hot.functions[0].name, "work");
        assert_eq!(hot.functions[0].self_samples, 50);
        assert!((hot.functions[0].percent - 83.3).abs() < 0.1);
        assert_eq!(hot.functions[1].name, "idle");
    }

    #[test]
    fn test_hot_functions_keeps_the_symbol_as_written() {
        // Unfolding the prefix would need `axle_common`, which this crate
        // does not depend on — the caller presents the name.
        let hot = hot_functions("main;__axle_stdlib_text___txtFormatDecimal 5\n", 10);
        assert_eq!(
            hot.functions[0].name,
            "__axle_stdlib_text___txtFormatDecimal"
        );
    }

    #[test]
    fn test_hot_functions_skips_a_malformed_line_and_keeps_the_rest() {
        let hot = hot_functions("garbage-with-no-count\nmain;a 7\n", 10);
        assert_eq!(hot.total_samples, 7);
        assert_eq!(hot.functions.len(), 1);
    }

    #[test]
    fn test_hot_functions_orders_a_tie_by_name() {
        let hot = hot_functions("x;b 4\ny;a 4\n", 10);
        assert_eq!(hot.functions[0].name, "a");
        assert_eq!(hot.functions[1].name, "b");
    }

    #[test]
    fn test_hot_functions_of_nothing_is_empty() {
        let hot = hot_functions("", 10);
        assert_eq!(hot.total_samples, 0);
        assert!(hot.functions.is_empty());
    }
}
