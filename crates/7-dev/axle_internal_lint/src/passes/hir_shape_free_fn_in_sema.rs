//! CONV-041 — a question the HIR can answer alone is a method of the HIR.
//!
//! A free function of sema that takes nothing but HIR nodes answers from their
//! shape: it needs no fact, no table and no pass. Kept beside the pass that
//! first asked it, it is not found by the next one, which writes it again, and
//! the two answers then drift apart. The method belongs in `axle_hir`, on the
//! node it reads, or in `axle_hir_core` when it reads a type.
//!
//! # What is counted
//!
//! A function outside every `impl`, returning a value, whose parameters are all
//! references to an HIR node or an HIR type. One other parameter is enough to
//! leave the rule: a program, a fact table or an id is what the pass knows and
//! the node does not.
//!
//! # A ratchet per crate
//!
//! Some of these functions state the premise of one pass and stay where they
//! are, and a signature does not say which. The rule therefore holds a count
//! instead of naming names. It fails in both directions: a count above the
//! ceiling is a new question asked outside the HIR, and a ceiling above the
//! count is room for a removed one to come back unseen.
//!
//! Entry: the corpus. Exit: at most one finding per crate.

use std::path::PathBuf;

use syn::{FnArg, Item, ReturnType, Type};

use super::scope::SEMA;
use super::{item_is_test_gated, line_of, Pass};
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

/// The nodes and types that answer for themselves.
const SHAPES: [&str; 13] = [
    "HirExpr",
    "HirExprKind",
    "HirStmt",
    "HirStmtKind",
    "HirBlock",
    "HirLValue",
    "HirPattern",
    "HirCallExpr",
    "HirLocal",
    "HirParameter",
    "HirField",
    "HirType",
    "HirTypeDef",
];

/// How many such functions a crate of sema still holds.
pub struct Ceiling {
    pub crate_name: &'static str,
    pub functions: usize,
}

/// The count as it stands. Lower a row in the commit that moves a function.
const CEILINGS: &[Ceiling] = &[
    Ceiling {
        crate_name: "axle_sema",
        functions: 0,
    },
    Ceiling {
        crate_name: "axle_sema_core",
        functions: 5,
    },
    Ceiling {
        crate_name: "axle_sema_facts",
        functions: 24,
    },
    Ceiling {
        crate_name: "axle_sema_lowering",
        functions: 38,
    },
    Ceiling {
        crate_name: "axle_sema_passes",
        functions: 193,
    },
];

/// The free functions of sema that read nothing but an HIR shape, held to a
/// ceiling per crate.
pub struct HirShapeFreeFnInSema {
    ceilings: &'static [Ceiling],
}

/// A function the rule counts, and where it is written.
struct Site {
    file: PathBuf,
    line: usize,
}

impl HirShapeFreeFnInSema {
    /// The rule against the crates' own ceilings.
    pub fn new() -> Self {
        Self { ceilings: CEILINGS }
    }

    /// The rule against other ceilings: how a test judges a fixture.
    pub fn judging(ceilings: &'static [Ceiling]) -> Self {
        Self { ceilings }
    }
}

impl Default for HirShapeFreeFnInSema {
    fn default() -> Self {
        Self::new()
    }
}

impl Pass for HirShapeFreeFnInSema {
    fn rule(&self) -> Rule {
        Rule::HirShapeFreeFnInSema
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        for ceiling in self.ceilings {
            let mut read = false;
            let mut sites = Vec::new();

            for file in corpus.production() {
                if !SEMA.covers(file) || file.crate_name() != Some(ceiling.crate_name) {
                    continue;
                }
                read = true;
                let lines = shape_questions(&file.ast.items);
                sites.extend(lines.into_iter().map(|line| Site {
                    file: file.path.clone(),
                    line,
                }));
            }

            // A crate the corpus does not hold has no count to compare.
            if read && sites.len() != ceiling.functions {
                report.push(ceiling.finding(&sites));
            }
        }
    }
}

impl Ceiling {
    /// One finding for the crate, not one per function: the subject is the
    /// count, and a list of every site would bury it.
    fn finding(&self, sites: &[Site]) -> Finding {
        let count = sites.len();
        let (verdict, remedy) = match count > self.functions {
            true => (
                "above",
                "write it as a method of the node or the type it reads, in `axle_hir` or \
                 `axle_hir_core`, after looking for the one that may already answer. A \
                 premise that belongs to one pass raises the crate's row of CEILINGS, in \
                 the commit that adds it"
                    .to_string(),
            ),
            false => (
                "below",
                format!(
                    "lower the crate's row of CEILINGS to {count}: a ceiling above the count \
                     lets a removed function come back unseen"
                ),
            ),
        };

        let first = sites.first();
        Finding {
            rule: Rule::HirShapeFreeFnInSema,
            file: first.map_or_else(|| self.crate_name.into(), |site| site.file.clone()),
            line: first.map_or(0, |site| site.line),
            found: format!(
                "`{}` holds {count} free function(s) that read only an HIR shape, {verdict} \
                 its ceiling of {}",
                self.crate_name, self.functions
            ),
            remedy,
        }
    }
}

/// The line of every free function of `items` that reads only an HIR shape,
/// inline modules included.
fn shape_questions(items: &[Item]) -> Vec<usize> {
    let mut lines = Vec::new();
    for item in items {
        if item_is_test_gated(item) {
            continue;
        }
        if let Item::Fn(function) = item {
            if asks_only_a_shape(&function.sig) {
                lines.push(line_of(function.sig.ident.span()));
            }
        }
        if let Item::Mod(module) = item {
            if let Some((_, inner)) = &module.content {
                lines.extend(shape_questions(inner));
            }
        }
    }
    lines
}

fn asks_only_a_shape(sig: &syn::Signature) -> bool {
    let answers = matches!(sig.output, ReturnType::Type(..));
    let reads_shapes = sig.inputs.iter().all(|arg| match arg {
        FnArg::Typed(param) => is_shape_reference(&param.ty),
        FnArg::Receiver(_) => false,
    });
    answers && !sig.inputs.is_empty() && reads_shapes
}

/// `&HirExpr`, whatever its lifetime and the module path in front of the name.
/// A `&mut` is a rewrite, not a question.
fn is_shape_reference(ty: &Type) -> bool {
    let Type::Reference(reference) = ty else {
        return false;
    };
    let Type::Path(named) = &*reference.elem else {
        return false;
    };
    let name = named.path.segments.last().map(|s| s.ident.to_string());
    reference.mutability.is_none() && name.is_some_and(|name| SHAPES.contains(&name.as_str()))
}
