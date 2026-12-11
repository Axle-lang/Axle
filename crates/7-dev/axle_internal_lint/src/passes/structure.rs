//! Four structural rules, each a shape a text scanner can only approximate.
//!
//! * **CONV-026** — a `HirFunction` literal absorbs its analysis-phase fields
//!   through `..Default::default()` rather than writing them out. Adding an
//!   analysis field must cost one edit, not N.
//! * **CONV-004** — no codegen carrier (`EmitState` / `ProgramCodegen`) holds a
//!   field naming a fact a HIR node struct already carries. A codegen cache
//!   that re-stores HIR data reopens the drift channel the founding contract
//!   closes. The subject — the fields `HirLocal` / `HirParameter` /
//!   `HirFunction` declare — is read from `axle_hir`, not carried here, so a
//!   stamp added there is covered the moment it lands.
//! * A **panicking inkwell downcast** (`into_int_value`, `into_pointer_type`,
//!   …) crashes with no diagnostic when the value is not of that shape.
//! * **The inline test module is the last item in its file**, so a rule that
//!   reasons about "production code" is not reading around a hole in the
//!   middle.
//!
//! What the tree settles for all four: a *name* is not an *occurrence*. The
//! text forms matched `uses_arena:[[:space:]]*false` anywhere, and the banned
//! `EmitState` field names anywhere in their file — so a doc comment
//! explaining why a mirror is forbidden was a violation, and the field written
//! in an unrelated struct was one too.

use std::collections::BTreeSet;

use syn::visit::{self, Visit};
use syn::{Item, Member};

use super::hir_fields::{self, name_words};
use super::scope::{Scope, CODEGEN, SEMA_AND_CODEGEN};
use super::{impl_item_is_test_gated, item_is_test_gated, line_of, Pass};
use crate::corpus::{Corpus, SourceFile};
use crate::report::{Finding, Report, Rule};

// ── CONV-026 — the HirFunction literal ────────────────────────────────────

/// The analysis-phase fields, each with the **default** a hand-written literal
/// would be restating.
///
/// The rule is not "never mention this field": `link_symbol: Some(symbol)` and
/// `fp_mode: declared.fp_mode` state real facts the site knows, and a literal
/// that also carries `..Default::default()` is exactly the prescribed shape.
/// What costs is writing the default *out*, because the next analysis field
/// then has to be added at every site that spelled its neighbours.
///
/// Reading the assigned value rather than the field name is what tells the two
/// apart, and it is what the text pattern encoded by matching `uses_arena:
/// false` rather than `uses_arena:`.
const ANALYSIS_DEFAULTS: [(&str, &str); 6] = [
    ("uses_arena", "false"),
    ("ctor_inits_all", "false"),
    ("effective_return_type", "HirType::Unit"),
    ("inline_hint", "InlineHint::None"),
    ("fp_mode", "FpMode::default()"),
    ("link_symbol", "None"),
];

pub struct HandwrittenHirFunction;

impl Pass for HandwrittenHirFunction {
    fn rule(&self) -> Rule {
        Rule::HandwrittenHirFunction
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        const SCOPE: Scope = SEMA_AND_CODEGEN;
        for file in corpus.production() {
            if !SCOPE.covers(file) {
                continue;
            }
            let mut w = StructLitWalk { out: Vec::new() };
            w.visit_file(&file.ast);
            for (line, field) in w.out {
                report.push(Finding {
                    rule: Rule::HandwrittenHirFunction,
                    file: file.path.clone(),
                    line,
                    found: format!("HirFunction {{ …, {field}: …, … }}"),
                    remedy: "absorb the analysis-phase fields with `..Default::default()` \
                             so a new one costs one edit rather than N"
                        .to_string(),
                });
            }
        }
    }
}

struct StructLitWalk {
    out: Vec<(usize, String)>,
}

/// `true` when the assigned expression *is* the field's default.
///
/// Compared as tokens with whitespace removed, so `HirType::Unit` and
/// `HirType :: Unit` are one value, and a qualified spelling
/// (`axle_hir_core::ty::HirType::Unit`) ends in it.
fn writes_the_default(expr: &syn::Expr, default: &str) -> bool {
    use quote::ToTokens as _;
    let written: String = expr
        .to_token_stream()
        .to_string()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let want: String = default.chars().filter(|c| !c.is_whitespace()).collect();
    written == want || written.ends_with(&format!("::{want}"))
}

impl<'ast> Visit<'ast> for StructLitWalk {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        if item_is_test_gated(item) {
            return;
        }
        visit::visit_item(self, item);
    }

    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        if impl_item_is_test_gated(item) {
            return;
        }
        visit::visit_impl_item(self, item);
    }

    fn visit_expr_struct(&mut self, lit: &'ast syn::ExprStruct) {
        let is_hir_function = lit
            .path
            .segments
            .last()
            .is_some_and(|s| s.ident == "HirFunction");
        if !is_hir_function {
            visit::visit_expr_struct(self, lit);
            return;
        }
        for f in &lit.fields {
            let Member::Named(name) = &f.member else {
                continue;
            };
            let n = name.to_string();
            let Some((_, default)) = ANALYSIS_DEFAULTS.iter().find(|(k, _)| *k == n) else {
                continue;
            };
            if writes_the_default(&f.expr, default) {
                self.out.push((line_of(name.span()), n));
            }
        }
        visit::visit_expr_struct(self, lit);
    }
}

// ── CONV-004 — no mirror of a stamped fact on a codegen carrier ───────────

/// The two objects that hold a codegen phase's own state — CONV-010's carriers.
///
/// Narrower than "every codegen struct" on purpose: a data record whose field
/// shares a word with a HIR field is not a mirror of it, and reporting those
/// would drown the rule until nobody reads it.
const CARRIERS: [&str; 2] = ["EmitState", "ProgramCodegen"];

/// The mirror spellings listed beside the derivation, because each names a fact
/// by reordering and qualifying the words of the HIR field (`local_slot_classes`
/// for `slot_class`), which the derivation alone cannot recover. Kept so a
/// reordered spelling stays rejected whatever the derivation answers.
const LEGACY_MIRRORS: [&str; 4] = [
    "nonneg_locals",
    "heap_buf_sizes",
    "local_slot_classes",
    "owned_ffi_string_locals",
];

pub struct EmitStateMirror;

impl EmitStateMirror {
    /// `true` when `field` names a fact a HIR node struct carries.
    ///
    /// Three grounds, any of which is enough: the field is one of the listed
    /// spellings, it is exactly a HIR field name, or every word of some HIR
    /// field's name appears among its own — `nonneg_by_local` mirrors
    /// `nonneg_locals` because the fact is the same whichever way the words
    /// move and however they are qualified.
    fn mirrors(field: &str, exact: &BTreeSet<String>, words: &[BTreeSet<String>]) -> bool {
        if LEGACY_MIRRORS.contains(&field) || exact.contains(field) {
            return true;
        }
        let mine = name_words(field);
        words.iter().any(|w| w.is_subset(&mine))
    }
}

impl Pass for EmitStateMirror {
    fn rule(&self) -> Rule {
        Rule::EmitStateMirror
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        const SCOPE: Scope = CODEGEN;
        let derived = hir_fields::node_field_names(corpus);
        // The crate is present and declares none of the node structs: the
        // subject went missing, so every comparison below would answer no.
        // Refuse rather than pass, the way a rule with nothing to look for must.
        if matches!(&derived, Some(names) if names.is_empty()) {
            report.push(Finding {
                rule: Rule::EmitStateMirror,
                file: "crates/0-base/axle_hir/src/program/model/bindings/binding.rs".into(),
                line: 0,
                found: "no `HirLocal` / `HirParameter` / `HirFunction` field read from \
                        `axle_hir`"
                    .to_string(),
                remedy: "this rule's subject is the fields those structs declare; none was \
                         read, which means they moved or did not parse, and the rule is \
                         checking nothing"
                    .to_string(),
            });
        }
        let empty = BTreeSet::new();
        let exact = derived.as_ref().unwrap_or(&empty);
        let words: Vec<BTreeSet<String>> = exact.iter().map(|n| name_words(n)).collect();

        for file in corpus.production() {
            if !SCOPE.covers(file) {
                continue;
            }
            for item in &file.ast.items {
                let Item::Struct(s) = item else { continue };
                let carrier = s.ident.to_string();
                if !CARRIERS.contains(&carrier.as_str()) {
                    continue;
                }
                for f in &s.fields {
                    let Some(name) = &f.ident else { continue };
                    let n = name.to_string();
                    if !Self::mirrors(&n, exact, &words) {
                        continue;
                    }
                    report.push(Finding {
                        rule: Rule::EmitStateMirror,
                        file: file.path.clone(),
                        line: line_of(name.span()),
                        found: format!("{carrier}.{n}"),
                        remedy: "read the fact off the HIR node through \
                                 `cg.current_local(id)`; a codegen cache that \
                                 re-stores HIR data reopens the drift channel"
                            .to_string(),
                    });
                }
            }
        }
    }
}

// ── A panicking inkwell downcast ──────────────────────────────────────────

/// `into_<shape>_value` / `into_<shape>_type` — each panics when the value is
/// not of that shape, with no diagnostic and no way for the caller to answer.
const DOWNCAST_SHAPES: [&str; 6] = ["int", "float", "pointer", "struct", "vector", "array"];

/// The one module that owns the guarded conversion, and so must perform it.
const DOWNCAST_DOOR: &str = "/axle_codegen_lowering/src/ops/mod.rs";

pub struct PanickingDowncast;

impl Pass for PanickingDowncast {
    fn rule(&self) -> Rule {
        Rule::PanickingDowncast
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        const SCOPE: Scope = CODEGEN;
        for file in corpus.production() {
            if !SCOPE.covers(file) || is_downcast_door(file) {
                continue;
            }
            let mut w = DowncastWalk { out: Vec::new() };
            w.visit_file(&file.ast);
            for (line, name) in w.out {
                report.push(Finding {
                    rule: Rule::PanickingDowncast,
                    file: file.path.clone(),
                    line,
                    found: format!(".{name}()"),
                    remedy:
                        "go through the guarded conversion in `axle_codegen_lowering/src/ops` — an \
                             inkwell downcast panics on the wrong shape, and a panic is \
                             not a diagnostic"
                            .to_string(),
                });
            }
        }
    }
}

fn is_downcast_door(file: &SourceFile) -> bool {
    format!("/{}", file.path.to_string_lossy().replace('\\', "/")).contains(DOWNCAST_DOOR)
}

/// `true` for `into_<shape>_value` / `into_<shape>_type`.
fn is_panicking_downcast(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("into_") else {
        return false;
    };
    let Some((shape, kind)) = rest.rsplit_once('_') else {
        return false;
    };
    (kind == "value" || kind == "type") && DOWNCAST_SHAPES.contains(&shape)
}

struct DowncastWalk {
    out: Vec<(usize, String)>,
}

impl<'ast> Visit<'ast> for DowncastWalk {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        if item_is_test_gated(item) {
            return;
        }
        visit::visit_item(self, item);
    }

    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        if impl_item_is_test_gated(item) {
            return;
        }
        visit::visit_impl_item(self, item);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        let name = call.method.to_string();
        if is_panicking_downcast(&name) {
            self.out.push((line_of(call.method.span()), name));
        }
        visit::visit_expr_method_call(self, call);
    }
}

// ── The inline test module is the last item in its file ───────────────────

pub struct TestModuleIsLast;

impl Pass for TestModuleIsLast {
    fn rule(&self) -> Rule {
        Rule::TestModuleIsLast
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        for file in corpus.files.iter() {
            if file.is_test_file() {
                continue;
            }
            let items = &file.ast.items;
            let Some(first_test) = items.iter().position(is_inline_test_module) else {
                continue;
            };
            // Everything after the first inline test module must be test code
            // too: a production item below one is what makes "where does
            // production stop" a question with two answers.
            for later in &items[first_test + 1..] {
                if item_is_test_gated(later) {
                    continue;
                }
                report.push(Finding {
                    rule: Rule::TestModuleIsLast,
                    file: file.path.clone(),
                    line: line_of(item_span(later)),
                    found: "a production item written below the inline test module".to_string(),
                    remedy: "move the test module to the end of the file, so a reader — \
                             and every rule that reasons about production code — sees one \
                             boundary rather than a hole in the middle"
                        .to_string(),
                });
                break;
            }
        }
    }
}

/// `true` for `#[cfg(test)] mod tests { … }` — a test module written **in**
/// the file.
///
/// A `#[cfg(test)] mod tests;` declaration points at another file and creates
/// no hole to bound, and a `#[cfg(test)] use …;` beside the production imports
/// is where it belongs. Counting either reported nineteen files that are
/// correctly written, which is how a rule stops being read.
fn is_inline_test_module(item: &syn::Item) -> bool {
    matches!(item, Item::Mod(m) if m.content.is_some() && item_is_test_gated(item))
}

/// A span to point at for any item kind. The identifier where there is one,
/// because that is what a reader looks for.
fn item_span(item: &syn::Item) -> proc_macro2::Span {
    use syn::spanned::Spanned;
    match item {
        Item::Fn(f) => f.sig.ident.span(),
        Item::Struct(s) => s.ident.span(),
        Item::Enum(e) => e.ident.span(),
        Item::Mod(m) => m.ident.span(),
        Item::Const(c) => c.ident.span(),
        Item::Static(s) => s.ident.span(),
        Item::Trait(t) => t.ident.span(),
        Item::Type(t) => t.ident.span(),
        other => other.span(),
    }
}
