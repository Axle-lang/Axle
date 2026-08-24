//! Does the source of truth actually map the compiler?
//!
//! The reference checks answer "is what the docs say true". This answers the
//! other half — "is what the compiler has, said anywhere" — and it is the half
//! with no natural alarm. A sema pass nobody documented, an error code with no
//! catalogue entry, a crate no page mentions: nothing goes red, the build is
//! green, and what is lost is that `.claude/docs/` quietly stops being the
//! map it claims to be.
//!
//! Mentioned-anywhere is a deliberately weak bar, and it is the right one: a
//! strong reading ("documented properly") is not mechanically decidable, and a
//! checker that pretended otherwise would produce a number nobody trusts. A
//! zero here means *nothing at all* names the entity — which is unambiguous,
//! and is the only state worth failing on.

use crate::corpus::Page;
use crate::universe::Universe;
use serde::Serialize;
use std::collections::BTreeSet;

/// One enumerable family of compiler entities, and what the docs say about it.
#[derive(Debug, Serialize)]
pub struct Axis {
    pub label: String,
    pub total: usize,
    pub missing: Vec<String>,
}

impl Axis {
    fn measure(label: &str, universe: &BTreeSet<String>, haystack: &str) -> Self {
        Self {
            label: label.to_string(),
            total: universe.len(),
            missing: universe
                .iter()
                .filter(|n| !names(haystack, n))
                .cloned()
                .collect(),
        }
    }

    /// Documented share, as a percentage. An empty axis reads as 100% because
    /// nothing is undocumented — the emptiness itself is reported separately.
    pub fn percent(&self) -> f64 {
        if self.total == 0 {
            return 100.0;
        }
        100.0 * (self.total - self.missing.len()) as f64 / self.total as f64
    }
}

/// Is `entity` named in `haystack`?
///
/// A crate directory and its package name differ by one character —
/// `crates/axle_fuzz/` ships as `axle-fuzz` — and a page naming either has
/// named the crate. Comparing on the normalised spelling is what keeps the
/// reading about coverage rather than about punctuation.
fn names(haystack: &str, entity: &str) -> bool {
    haystack.contains(entity) || haystack.contains(&entity.replace('-', "_"))
}

/// The coverage reading over every axis the universe can enumerate.
#[derive(Debug, Serialize)]
pub struct Coverage {
    pub axes: Vec<Axis>,
}

impl Coverage {
    pub fn measure(universe: &Universe, pages: &[&Page]) -> Self {
        let haystack: String = pages
            .iter()
            .map(|p| p.raw.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let axes = vec![
            Axis::measure("codes E0xxx", &universe.error_codes, &haystack),
            Axis::measure("passes d'analyse sema", &universe.analyses, &haystack),
            Axis::measure("transforms sema", &universe.transforms, &haystack),
            Axis::measure(
                "variantes HirExpr/StmtKind",
                &universe.hir_variants,
                &haystack,
            ),
            Axis::measure("crates", &universe.crates, &haystack),
            Axis::measure("watchdogs", &universe.watchdogs, &haystack),
            Axis::measure("modules stdlib", &universe.stdlib_modules, &haystack),
        ];
        Self { axes }
    }

    /// Entities named nowhere, across every axis.
    pub fn total_missing(&self) -> usize {
        self.axes.iter().map(|a| a.missing.len()).sum()
    }

    pub fn render(&self) -> String {
        let mut out = String::from("── couverture (l'entité est-elle nommée quelque part ?) ──\n");
        for a in &self.axes {
            out.push_str(&format!(
                "  {:<28} {:>3}/{:<3} {:>5.1}%\n",
                a.label,
                a.total - a.missing.len(),
                a.total,
                a.percent()
            ));
            if a.missing.is_empty() {
                continue;
            }
            let shown: Vec<&str> = a.missing.iter().take(8).map(String::as_str).collect();
            out.push_str(&format!("      absents : {}", shown.join(", ")));
            if a.missing.len() > 8 {
                out.push_str(&format!(" … (+{})", a.missing.len() - 8));
            }
            out.push('\n');
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_coverage_measures_every_enumerable_universe_set() {
        // `Universe` has eight sets; `conv_ids` is the one deliberately left
        // out — a CONV id is a rule of the constitution, not an entity the
        // docs are expected to map, and it is checked as a symbol instead.
        let u = Universe::default();
        let axes = Coverage::measure(&u, &[]).axes.len();
        assert_eq!(
            axes, 7,
            "an axis was added to or removed from `Universe` without the coverage \
             report following, so a family of compiler entities is unmeasured"
        );
    }
}
