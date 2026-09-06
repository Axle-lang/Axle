//! CONV-002 — `match &expr.kind` only in the declared dispatchers.
//!
//! Matching on `HirExprKind` / `HirStmtKind` to pick an emission shape is the
//! canonical "codegen reads, sema decides" violation: the decision belongs in
//! a sema pass that stamps a field, and codegen reads the field.
//!
//! The whitelist is the canonical routing dispatchers plus the declared
//! variant unpackers — files that resolve an *address* from a variant and
//! decide nothing, the answer having come from a stamp. A file joins it only
//! for that reason, never to silence a violation.
//!
//! # The question the text form could not ask
//!
//! The scanner matched `match &<ident>.kind` on one line, which is a spelling
//! of the rule rather than the rule. It misses the same decision written over
//! two lines, or through a scrutinee that is not a bare identifier
//! (`match &self.node().kind`, `match &a.b.kind`). Widened to "any `.kind`",
//! it gains the opposite fault: `matches!(f.kind, HirFunctionKind::Free)` is a
//! read of a stamped classification and not an expression shape at all.
//!
//! So the question is asked where CONV-002 actually draws it — on the
//! **variants being matched**. An arm naming `HirExprKind::…` or
//! `HirStmtKind::…` is the decision the rule is about, whatever the scrutinee
//! looks like and however the lines fall.

use syn::visit::Visit;

use super::{impl_item_is_test_gated, item_is_test_gated, line_of, Pass};
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

/// The crate this rule is about. CONV-002 is a codegen discipline: sema
/// matches on `kind` constantly, and must.
const CRATE: &str = "axle_codegen";

/// The canonical dispatchers, and the declared variant unpackers beside them.
///
/// Repository-relative, forward slashes. Each entry is a file that routes or
/// addresses; none of them decides an emission shape.
const WHITELIST: &[&str] = &[
    // The two routing tables: a `match` over every variant, emitting no IR.
    "crates/3-codegen/axle_codegen/src/hir_codegen/expr/dispatcher.rs",
    "crates/3-codegen/axle_codegen/src/hir_codegen/stmt/dispatcher.rs",
    // Emission-routing helpers that unpack one variant for an addressing path.
    "crates/3-codegen/axle_codegen/src/hir_codegen/assignment/mod.rs",
    "crates/3-codegen/axle_codegen/src/hir_codegen/concurrency/spawn.rs",
    "crates/3-codegen/axle_codegen/src/hir_codegen/mem/index/gep.rs",
    "crates/3-codegen/axle_codegen/src/hir_codegen/mem/index/receiver.rs",
    "crates/3-codegen/axle_codegen/src/hir_codegen/loops/range/compare.rs",
    "crates/3-codegen/axle_codegen/src/hir_codegen/expr/args.rs",
    // A declared unpacker in the reading surface: recovers the (class, field)
    // pair a stamped layout decision is keyed on. The answer is the stamp's.
    "crates/3-codegen/axle_codegen/src/hir_codegen/read/place.rs",
];

pub struct KindMatchOutsideDispatcher;

impl Pass for KindMatchOutsideDispatcher {
    fn rule(&self) -> Rule {
        Rule::KindMatchOutsideDispatcher
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        for file in corpus.production() {
            if file.crate_name() != Some(CRATE) {
                continue;
            }
            let rel = file.path.to_string_lossy().replace('\\', "/");
            if WHITELIST.contains(&rel.as_str()) {
                continue;
            }
            let mut v = Walk { out: Vec::new() };
            v.visit_file(&file.ast);
            for (line, found) in v.out {
                report.push(Finding {
                    rule: Rule::KindMatchOutsideDispatcher,
                    file: file.path.clone(),
                    line,
                    found,
                    remedy: "stamp the decision on the HIR in a sema pass and read the \
                             field here, or — if this file routes rather than decides — \
                             add it to the dispatcher whitelist with its justification"
                        .to_string(),
                });
            }
        }
    }
}

struct Walk {
    out: Vec<(usize, String)>,
}

/// The HIR enums whose variants encode an expression or statement *shape*.
///
/// `HirFunctionKind` and its relatives are deliberately absent: they classify
/// a declaration, are stamped by sema, and reading one is what CONV-001 asks
/// codegen to do rather than what CONV-002 forbids.
const SHAPE_ENUMS: [&str; 2] = ["HirExprKind", "HirStmtKind"];

/// `true` when a pattern names a variant of one of those enums.
fn names_a_shape_variant(pat: &syn::Pat) -> bool {
    fn path_is_shape(path: &syn::Path) -> bool {
        path.segments
            .iter()
            .any(|s| SHAPE_ENUMS.contains(&s.ident.to_string().as_str()))
    }
    match pat {
        syn::Pat::Path(p) => path_is_shape(&p.path),
        syn::Pat::TupleStruct(t) => path_is_shape(&t.path),
        syn::Pat::Struct(s) => path_is_shape(&s.path),
        syn::Pat::Reference(r) => names_a_shape_variant(&r.pat),
        syn::Pat::Paren(p) => names_a_shape_variant(&p.pat),
        syn::Pat::Or(o) => o.cases.iter().any(names_a_shape_variant),
        syn::Pat::Ident(i) => i
            .subpat
            .as_ref()
            .is_some_and(|(_, p)| names_a_shape_variant(p)),
        _ => false,
    }
}

impl<'ast> Visit<'ast> for Walk {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        if item_is_test_gated(item) {
            return;
        }
        syn::visit::visit_item(self, item);
    }

    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        if impl_item_is_test_gated(item) {
            return;
        }
        syn::visit::visit_impl_item(self, item);
    }

    fn visit_expr_match(&mut self, m: &'ast syn::ExprMatch) {
        if m.arms.iter().any(|a| names_a_shape_variant(&a.pat)) {
            self.out.push((
                line_of(m.match_token.span),
                "match on a HIR expr/stmt kind".to_string(),
            ));
        }
        syn::visit::visit_expr_match(self, m);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        // `matches!(&e.kind, HirExprKind::Call(..))` is the same decision in one
        // expression. `syn` does not parse a macro body, so the variant is read
        // off the token stream — still tokens, never text, so a reformatted
        // invocation is the same shape.
        if mac.path.is_ident("matches") {
            let names_shape = mac.tokens.clone().into_iter().any(|t| {
                matches!(&t, proc_macro2::TokenTree::Ident(i)
                    if SHAPE_ENUMS.contains(&i.to_string().as_str()))
            });
            if names_shape {
                self.out.push((
                    line_of(mac.path.segments[0].ident.span()),
                    "matches! on a HIR expr/stmt kind".to_string(),
                ));
            }
        }
        syn::visit::visit_macro(self, mac);
    }
}
