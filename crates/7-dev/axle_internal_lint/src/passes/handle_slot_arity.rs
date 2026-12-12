//! The handle-slot contract tests sweep every `HirType` variant.
//!
//! `contract_tests.rs` holds the transport contract of the `i64` handle slot by
//! a list: `every_hir_type_variant` hands the sweeps one representative per
//! variant, and each sweep asks the classifying `match`
//! (`HirType::is_handle_portable`) the same question of every row. The
//! classifier is a total `match`, so the compiler makes sure it names every
//! variant; nothing makes sure the **list** does. A variant added to the enum
//! and left out of the list leaves every guard green — the rows present are
//! distinct, each agrees with the classifier, and their count is unchanged —
//! and the variant is never swept.
//!
//! No stable construct ties a list's length to an enum's arity
//! (`core::mem::variant_count` is not stable), so the tie is asked of the syntax
//! tree: the variants the classifier's arms name, against the representatives
//! the list holds. Equal sets and equal lengths, or the pass reports which
//! variant is missing.
//!
//! Entry: the corpus. Exit: one finding when the two disagree, or when either
//! side cannot be read or is declared more than once in its crate — a pass that
//! cannot find its one subject refuses rather than passing in silence, and
//! reads no second function that merely shares a name.

use std::collections::BTreeSet;
use std::path::PathBuf;

use syn::punctuated::Punctuated;
use syn::visit::{self, Visit};

use super::{line_of, Pass};
use crate::corpus::{Corpus, SourceFile};
use crate::report::{Finding, Report, Rule};

pub struct HandleSlotArity;

/// The enum whose variants are swept.
const ENUM: &str = "HirType";

/// The crate, file and function holding the classifying `match`. The file is
/// where a refusal points: the place the function is expected to be.
const CLASSIFIER_CRATE: &str = "axle_hir_core";
const CLASSIFIER_FILE: &str = "crates/0-base/axle_hir_core/src/ty/classify/storage.rs";
const CLASSIFIER_FN: &str = "is_handle_portable";

/// The crate, file and function holding the list of representatives.
const LIST_CRATE: &str = "axle_codegen_lowering";
const LIST_FILE: &str = "crates/3-codegen/axle_codegen_lowering/src/concurrency/contract_tests.rs";
const LIST_FN: &str = "every_hir_type_variant";

/// What looking a subject up in the corpus answered.
enum Lookup<T> {
    Found(T),
    /// Nothing in the crate has the name, or what has it is not the subject.
    Missing,
    /// Several things have the name, so none can be called the subject.
    Ambiguous,
}

/// The list as the sweeps see it.
struct Listed {
    file: PathBuf,
    line: usize,
    /// How many rows the list has.
    rows: usize,
    /// The variant each row represents; a row naming none is absent here but
    /// still counted in `rows`.
    variants: BTreeSet<String>,
}

impl Pass for HandleSlotArity {
    fn rule(&self) -> Rule {
        Rule::HandleSlotListArity
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        let Some(classified) = found_or_refuse(
            classified_variants(corpus),
            report,
            Subject {
                file: CLASSIFIER_FILE,
                function: CLASSIFIER_FN,
                missing_message: "the classifying `match` over the enum was not found",
            },
        ) else {
            return;
        };
        let Some(listed) = found_or_refuse(
            listed_rows(corpus),
            report,
            Subject {
                file: LIST_FILE,
                function: LIST_FN,
                missing_message:
                    "the list of representatives was not found as a `vec![…]` of tuples",
            },
        ) else {
            return;
        };
        let missing: Vec<&String> = classified.difference(&listed.variants).collect();
        let unclassified: Vec<&String> = listed.variants.difference(&classified).collect();
        if missing.is_empty() && unclassified.is_empty() && listed.rows == classified.len() {
            return;
        }
        report.push(Finding {
            rule: Rule::HandleSlotListArity,
            file: listed.file,
            line: listed.line,
            found: format!(
                "{} representatives for {} classified variants; missing {}, not classified {}",
                listed.rows,
                classified.len(),
                names(&missing),
                names(&unclassified),
            ),
            remedy: format!(
                "add one `({ENUM}::…)` row per missing variant to `{LIST_FN}` and raise the \
                 count asserted beside its sweeps; a variant left out is never swept, \
                 and every other guard stays green over the gap"
            ),
        });
    }
}

/// One side of the comparison: where it is expected and what it is called.
struct Subject {
    file: &'static str,
    function: &'static str,
    /// The phrase to report when the side is not found.
    missing_message: &'static str,
}

/// The value of a lookup, or `None` after reporting why a side cannot be read.
fn found_or_refuse<T>(lookup: Lookup<T>, report: &mut Report, subject: Subject) -> Option<T> {
    let found = match lookup {
        Lookup::Found(value) => return Some(value),
        Lookup::Missing => subject.missing_message.to_string(),
        Lookup::Ambiguous => format!(
            "`{}` is declared more than once in its crate, so which one is read is undecidable",
            subject.function
        ),
    };
    report.push(Finding {
        rule: Rule::HandleSlotListArity,
        file: subject.file.into(),
        line: 0,
        found,
        remedy: format!(
            "this rule compares `{CLASSIFIER_FN}`'s arms with `{LIST_FN}`'s rows; without \
             exactly one of each it compares nothing, and a moved or reshaped function \
             needs the rule's constants pointed at it"
        ),
    });
    None
}

fn names(variants: &[&String]) -> String {
    if variants.is_empty() {
        return "none".to_string();
    }
    variants
        .iter()
        .map(|v| v.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The variants the classifier's `match` names in its arms.
fn classified_variants(corpus: &Corpus) -> Lookup<BTreeSet<String>> {
    let bodies: Vec<&syn::Block> = corpus
        .production()
        .filter(|f| f.crate_name() == Some(CLASSIFIER_CRATE))
        .flat_map(|file| bodies_named(file, CLASSIFIER_FN))
        .collect();
    match bodies.as_slice() {
        [body] => {
            let mut arms = MatchArms::default();
            arms.visit_block(body);
            if arms.matched {
                Lookup::Found(arms.variants)
            } else {
                Lookup::Missing
            }
        }
        [] => Lookup::Missing,
        _ => Lookup::Ambiguous,
    }
}

/// The rows of the list of representatives.
///
/// Read from every file of the crate, not only production ones: the list is
/// `#[cfg(test)]` code, which is where the sweeps that consume it live.
fn listed_rows(corpus: &Corpus) -> Lookup<Listed> {
    let declared: Vec<(&SourceFile, &syn::Block)> = corpus
        .files
        .iter()
        .filter(|f| f.crate_name() == Some(LIST_CRATE))
        .flat_map(|file| {
            bodies_named(file, LIST_FN)
                .into_iter()
                .map(move |body| (file, body))
        })
        .collect();
    match declared.as_slice() {
        [(file, body)] => rows_of(file, body).map_or(Lookup::Missing, Lookup::Found),
        [] => Lookup::Missing,
        _ => Lookup::Ambiguous,
    }
}

/// The `vec![…]` of tuples in the list function's body.
fn rows_of(file: &SourceFile, body: &syn::Block) -> Option<Listed> {
    let mut macros = VecMacro::default();
    macros.visit_block(body);
    let mac = macros.found?;
    let rows = mac
        .parse_body_with(Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated)
        .ok()?;
    let variants = rows.iter().filter_map(represented_variant).collect();
    Some(Listed {
        file: file.path.clone(),
        line: mac
            .path
            .segments
            .first()
            .map_or(0, |s| line_of(s.ident.span())),
        rows: rows.len(),
        variants,
    })
}

/// The variant a `("Name", HirType::Name(…))` row represents: the first path
/// into the enum in its second element.
fn represented_variant(row: &syn::Expr) -> Option<String> {
    let syn::Expr::Tuple(tuple) = row else {
        return None;
    };
    let value = tuple.elems.iter().nth(1)?;
    let mut first = FirstVariant::default();
    first.visit_expr(value);
    first.found
}

/// The variant a path names when it goes through the enum.
fn enum_variant(path: &syn::Path) -> Option<String> {
    let segments: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
    match segments.as_slice() {
        [.., owner, variant] if owner == ENUM => Some(variant.clone()),
        _ => None,
    }
}

/// The body of every function of a file named `name`, wherever it is declared:
/// free, or in an `impl`.
fn bodies_named<'a>(file: &'a SourceFile, name: &'static str) -> Vec<&'a syn::Block> {
    let mut finder = FnFinder {
        name,
        found: Vec::new(),
    };
    finder.visit_file(&file.ast);
    finder.found
}

struct FnFinder<'ast> {
    name: &'static str,
    found: Vec<&'ast syn::Block>,
}

impl<'ast> Visit<'ast> for FnFinder<'ast> {
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        if item.sig.ident == self.name {
            self.found.push(&item.block);
        }
        visit::visit_item_fn(self, item);
    }

    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        if item.sig.ident == self.name {
            self.found.push(&item.block);
        }
        visit::visit_impl_item_fn(self, item);
    }
}

/// The variants named by the patterns of the first `match` in a body.
#[derive(Default)]
struct MatchArms {
    matched: bool,
    variants: BTreeSet<String>,
}

impl<'ast> Visit<'ast> for MatchArms {
    fn visit_expr_match(&mut self, node: &'ast syn::ExprMatch) {
        if self.matched {
            return;
        }
        self.matched = true;
        for arm in &node.arms {
            let mut paths = PatternVariants::default();
            paths.visit_pat(&arm.pat);
            self.variants.extend(paths.variants);
        }
    }
}

/// Every variant of the enum a pattern names, or-patterns included.
#[derive(Default)]
struct PatternVariants {
    variants: BTreeSet<String>,
}

impl<'ast> Visit<'ast> for PatternVariants {
    fn visit_path(&mut self, path: &'ast syn::Path) {
        self.variants.extend(enum_variant(path));
        visit::visit_path(self, path);
    }
}

/// The first `vec![…]` in a body.
#[derive(Default)]
struct VecMacro<'ast> {
    found: Option<&'ast syn::Macro>,
}

impl<'ast> Visit<'ast> for VecMacro<'ast> {
    fn visit_expr_macro(&mut self, node: &'ast syn::ExprMacro) {
        if self.found.is_none() && node.mac.path.is_ident("vec") {
            self.found = Some(&node.mac);
        }
        visit::visit_expr_macro(self, node);
    }
}

/// The first path into the enum an expression holds, in source order.
#[derive(Default)]
struct FirstVariant {
    found: Option<String>,
}

impl<'ast> Visit<'ast> for FirstVariant {
    fn visit_path(&mut self, path: &'ast syn::Path) {
        if self.found.is_none() {
            self.found = enum_variant(path);
        }
        visit::visit_path(self, path);
    }
}
