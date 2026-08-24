//! How well the pages point at each other.
//!
//! A tree with no broken links can still be a bad tree: a page nothing links
//! to is a page nobody finds, and a page eight hops from the index is a page
//! nobody reaches. Neither shows up as an error anywhere, which is why they
//! are measured rather than checked — the numbers are the review material for
//! a human deciding whether the mesh is doing its job.
//!
//! Four readings, in the order they matter:
//!
//! * **unreachable** from the root index — the page exists and is invisible.
//! * **orphans** — nothing links to it; reachable only if it *is* the root.
//! * **dead ends** — it links nowhere, so a reader who lands there stops.
//! * **depth** — how far the furthest page sits from the index.
//!
//! Hubs are reported for the opposite reason: the most-cited pages are where
//! a wrong claim propagates furthest, so they are where review time is worth
//! the most.

use crate::corpus::Page;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;

/// The mesh readings for one documentation tree.
#[derive(Debug, Serialize)]
pub struct Mesh {
    pub root: String,
    pub pages: usize,
    pub edges: usize,
    pub unreachable: Vec<String>,
    pub orphans: Vec<String>,
    pub dead_ends: Vec<String>,
    pub max_depth: usize,
    /// `(page, inbound link count)`, most-cited first.
    pub hubs: Vec<(String, usize)>,
}

impl Mesh {
    /// Build the graph over `pages`, entered at `root` (a page's relative
    /// path — conventionally the tree's `README.md`).
    pub fn build(pages: &[&Page], root: &str) -> Self {
        let index: BTreeMap<&PathBuf, &Page> = pages.iter().map(|p| (&p.path, *p)).collect();
        let mut out_edges: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        let mut inbound: BTreeMap<&str, usize> =
            pages.iter().map(|p| (p.rel.as_str(), 0)).collect();
        let mut edges = 0usize;

        for page in pages {
            let targets = out_edges.entry(page.rel.as_str()).or_default();
            for dest in crate::checks::links::outgoing_pages(page, &index) {
                if dest == page.rel {
                    continue;
                }
                if targets.insert(dest) {
                    edges += 1;
                    if let Some(n) = inbound.get_mut(dest) {
                        *n += 1;
                    }
                }
            }
        }

        let reached = walk(&out_edges, root);
        let unreachable = pages
            .iter()
            .filter(|p| !reached.contains_key(p.rel.as_str()))
            .map(|p| p.rel.clone())
            .collect();
        let orphans = inbound
            .iter()
            .filter(|(rel, n)| **n == 0 && **rel != root)
            .map(|(rel, _)| rel.to_string())
            .collect();
        let dead_ends = out_edges
            .iter()
            .filter(|(_, t)| t.is_empty())
            .map(|(rel, _)| rel.to_string())
            .collect();
        let max_depth = reached.values().copied().max().unwrap_or(0);

        let mut hubs: Vec<(String, usize)> = inbound
            .into_iter()
            .map(|(rel, n)| (rel.to_string(), n))
            .collect();
        hubs.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        hubs.truncate(8);

        Self {
            root: root.to_string(),
            pages: pages.len(),
            edges,
            unreachable,
            orphans,
            dead_ends,
            max_depth,
            hubs,
        }
    }

    pub fn render(&self) -> String {
        let mut out = format!(
            "── maillage ({}) ──\n  {} pages, {} liens\n  profondeur max depuis {} : {}\n",
            self.root, self.pages, self.edges, self.root, self.max_depth
        );
        for (label, set) in [
            ("INATTEIGNABLES depuis l'index", &self.unreachable),
            ("orphelines (rien ne les cite)", &self.orphans),
            ("culs-de-sac (ne citent rien)", &self.dead_ends),
        ] {
            out.push_str(&format!("  {label} : {}\n", set.len()));
            for p in set.iter().take(6) {
                out.push_str(&format!("      {p}\n"));
            }
            if set.len() > 6 {
                out.push_str(&format!("      … et {} autres\n", set.len() - 6));
            }
        }
        out.push_str("  hubs (les plus cités — où une erreur se propage le plus loin) :\n");
        for (p, n) in &self.hubs {
            out.push_str(&format!("      {n:3}  {p}\n"));
        }
        out
    }
}

/// Breadth-first from `root`, returning each reached page with its depth.
fn walk<'a>(
    edges: &BTreeMap<&'a str, BTreeSet<&'a str>>,
    root: &'a str,
) -> BTreeMap<&'a str, usize> {
    let mut depth = BTreeMap::new();
    if !edges.contains_key(root) {
        return depth;
    }
    depth.insert(root, 0);
    let mut queue = VecDeque::from([root]);
    while let Some(here) = queue.pop_front() {
        let d = depth.get(here).copied().unwrap_or(0);
        let Some(next) = edges.get(here) else {
            continue;
        };
        for n in next {
            if !depth.contains_key(n) {
                depth.insert(n, d + 1);
                queue.push_back(n);
            }
        }
    }
    depth
}
