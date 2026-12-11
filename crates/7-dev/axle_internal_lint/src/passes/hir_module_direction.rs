//! `axle_hir`'s top-level modules read downward.
//!
//! The crate is one compilation unit, so the compiler accepts a type that names
//! an expression and a verdict that names the program. Each such read ties the
//! vocabulary a node is written in to the node itself: the type language cannot
//! be read, moved or tested without the tree, and a module that should sit
//! under everything depends on what sits on top. This rule gives every
//! top-level module a layer and refuses a read that climbs.
//!
//! Modules of one layer may name each other: `expr`, `stmt` and `pattern` are
//! one tree, and a statement holds expressions as surely as a block expression
//! holds statements.
//!
//! # The allowlist is debt
//!
//! A climb the crate holds is listed in [`LISTED`] with what has to move for it
//! to go. The list only shrinks: a row no code climbs any more is reported, so
//! a removed edge cannot stand in the list as a licence for its return. The
//! graph itself — module ownership, edges, what is production, which module a
//! root re-export comes from — is [`ModuleGraph`]'s.
//!
//! Entry: the corpus. Exit: one finding per unlisted climb, per stale row, per
//! module without a layer and per layer row naming no module.

use std::collections::BTreeSet;
use std::path::PathBuf;

use super::module_graph::{CrateDir, ModuleGraph};
use super::Pass;
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

/// The crate this rule reads.
const HIR: CrateDir = CrateDir {
    path: "crates/0-base/axle_hir",
};

/// The modules that may name each other, and what they hold together.
pub struct Layer {
    pub holds: &'static str,
    pub modules: &'static [&'static str],
}

/// The layers, lowest first: a module reads its own layer and the ones before.
const LAYERS: &[Layer] = &[
    Layer {
        holds: "identities, operators and the names sema and codegen share",
        modules: &["ids", "ops", "naming"],
    },
    Layer {
        holds: "the pass and rule behind a stamped fact",
        modules: &["stamp"],
    },
    Layer {
        holds: "the type language",
        modules: &["ty", "cast_between"],
    },
    Layer {
        holds: "what a node carries and what the language defines statically",
        modules: &["verdict", "tables", "analysis", "decision"],
    },
    Layer {
        holds: "the tree",
        modules: &["expr", "stmt", "pattern"],
    },
    Layer {
        holds: "the program model",
        modules: &["program"],
    },
    Layer {
        holds: "the walk over the tree and the program",
        modules: &["visitor"],
    },
    Layer {
        holds: "what reads or rebuilds a finished program",
        modules: &["build", "query", "pretty", "suspension", "stdlib_metadata"],
    },
];

/// A climb the crate holds: `from` reads `to`, which sits in a layer above it.
pub struct ListedClimb {
    pub from: &'static str,
    pub to: &'static str,
    pub reason: &'static str,
}

/// The climbs, one row each. A row is debt, not policy.
const LISTED: &[ListedClimb] = &[
    ListedClimb {
        from: "decision",
        to: "expr",
        reason: "`fields` names the inputs of one expression for the dump that prints them",
    },
    ListedClimb {
        from: "expr",
        to: "program",
        reason: "the allocation strategy, the count proof and the async drop kind are stored on expressions and defined in the program model, and one place question asks the program whether a type is an aggregate value",
    },
    ListedClimb {
        from: "expr",
        to: "visitor",
        reason: "`contains_call` scans a subtree with the visitor",
    },
    ListedClimb {
        from: "program",
        to: "stdlib_metadata",
        reason: "`Visibility` is defined beside the blob's type language, and the native-result door reads a function export",
    },
    ListedClimb {
        from: "program",
        to: "visitor",
        reason: "the fingerprint, the well-formedness check and the node-id census walk the program",
    },
    ListedClimb {
        from: "stamp",
        to: "expr",
        reason: "the stamp of a bounds-check policy is implemented beside `Stamped`",
    },
    ListedClimb {
        from: "stmt",
        to: "program",
        reason: "`DataInit` is imported through the program's re-export, and the select-diamond accessors are methods of `HirProgram` written beside the statement",
    },
    ListedClimb {
        from: "stmt",
        to: "visitor",
        reason: "`stmt_count` walks a block with the visitor",
    },
    ListedClimb {
        from: "ty",
        to: "expr",
        reason: "the alignment and signedness verdicts are defined beside the expressions that carry them, and the storage tier of an allocation is asked of `HirExpr` from the type language",
    },
    ListedClimb {
        from: "ty",
        to: "program",
        reason: "the questions asked of the type table are written beside the type language",
    },
    ListedClimb {
        from: "ty",
        to: "verdict",
        reason: "the release an abandoned block needs is computed from its tier",
    },
    ListedClimb {
        from: "verdict",
        to: "expr",
        reason: "pointer nullability is read off an operand expression from the verdict's own file",
    },
];

/// No module of `axle_hir` reads a layer above its own, beyond the listed climbs.
pub struct HirModuleDirection {
    layers: &'static [Layer],
    listed: &'static [ListedClimb],
}

impl HirModuleDirection {
    /// The rule against the crate's own tables, [`LAYERS`] and [`LISTED`].
    pub const fn new() -> Self {
        Self {
            layers: LAYERS,
            listed: LISTED,
        }
    }

    /// The rule against other tables — how a test judges a fixture against the
    /// layers and climbs it was written with rather than the crate's.
    pub const fn judging(layers: &'static [Layer], listed: &'static [ListedClimb]) -> Self {
        Self { layers, listed }
    }

    /// How far up `module` sits, lowest layer first, or `None` when no layer
    /// names it.
    fn layer_of(&self, module: &str) -> Option<usize> {
        self.layers
            .iter()
            .position(|layer| layer.modules.contains(&module))
    }

    /// Whether `from` reading `to` goes up a layer. A module without a layer
    /// climbs nowhere: its missing row is reported on its own.
    fn climbs(&self, from: &str, to: &str) -> bool {
        match (self.layer_of(from), self.layer_of(to)) {
            (Some(reader), Some(read)) => read > reader,
            (None, _) | (_, None) => false,
        }
    }

    fn is_listed(&self, from: &str, to: &str) -> bool {
        self.listed
            .iter()
            .any(|row| row.from == from && row.to == to)
    }

    /// Report the modules no layer names and the layer rows no module answers:
    /// either leaves a part of the crate the rule does not judge.
    fn report_table_gaps(&self, graph: &ModuleGraph, report: &mut Report) {
        for module in &graph.modules {
            if self.layer_of(module).is_none() {
                report.push(at_the_root(
                    format!("`{module}` has no layer"),
                    "add it to the `LAYERS` row of what it holds: a module the table \
                     does not name may read anything",
                ));
            }
        }
        for layer in self.layers {
            for module in layer.modules {
                if !graph.modules.contains(*module) {
                    report.push(at_the_root(
                        format!(
                            "`{module}` is in the layer of {} but the crate declares no such module",
                            layer.holds
                        ),
                        "delete the name from `LAYERS`: a row for a module that left \
                         judges nothing",
                    ));
                }
            }
        }
    }
}

impl Default for HirModuleDirection {
    fn default() -> Self {
        Self::new()
    }
}

impl Pass for HirModuleDirection {
    fn rule(&self) -> Rule {
        Rule::HirModuleDirection
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        let Some(graph) = ModuleGraph::of(corpus, HIR) else {
            report.push(at_the_root(
                "the crate root was not read".to_string(),
                "this rule reads the module tree from `lib.rs`; without it nothing was checked",
            ));
            return;
        };
        for file in &graph.unreached {
            report.push(Finding {
                rule: Rule::HirModuleDirection,
                file: file.clone(),
                line: 0,
                found: "a file the module tree from lib.rs does not reach".to_string(),
                remedy: "declare it with `mod` in the module that owns it, or delete it: \
                         its imports were not read, and a graph that silently reads part \
                         of the crate certifies the rest"
                    .to_string(),
            });
        }
        for module in &graph.globbed {
            report.push(at_the_root(
                format!("the crate root imports `{module}::*`"),
                "name what the root brings up: a `crate::Name` reaching a module \
                 through a glob is an edge this rule cannot see",
            ));
        }
        if graph.modules.len() < 2 || graph.scanned == 0 {
            report.push(at_the_root(
                "the module graph is empty".to_string(),
                "a rule that reads nothing certifies nothing",
            ));
            return;
        }
        self.report_table_gaps(&graph, report);

        let mut climbing: BTreeSet<(&str, &str)> = BTreeSet::new();
        for edge in graph.edges() {
            if !self.climbs(edge.from, edge.to) {
                continue;
            }
            climbing.insert((edge.from, edge.to));
            if self.is_listed(edge.from, edge.to) {
                continue;
            }
            report.push(Finding {
                rule: Rule::HirModuleDirection,
                file: edge.site.file.clone(),
                line: edge.site.line,
                found: format!("`{}` reads `{}`, a layer above it", edge.from, edge.to),
                remedy: "give the method to the type that owns the question, or bring \
                         the type both sides store down to the lower module, rather \
                         than listing the climb"
                    .to_string(),
            });
        }
        for row in self.listed {
            if climbing.contains(&(row.from, row.to)) {
                continue;
            }
            report.push(at_the_root(
                format!(
                    "`{}->{}` is listed but no code climbs it ({})",
                    row.from, row.to, row.reason
                ),
                "delete the row from `LISTED`: the list only shrinks, and a stale row \
                 is a licence for the edge's return",
            ));
        }
    }
}

/// A finding about the crate as a whole, filed on its root.
fn at_the_root(found: String, remedy: &str) -> Finding {
    Finding {
        rule: Rule::HirModuleDirection,
        file: PathBuf::from(HIR.root_file()),
        line: 0,
        found,
        remedy: remedy.to_string(),
    }
}
