//! The passes, and the two helpers every one of them needs.
//!
//! A pass is handed the whole [`Corpus`] and appends to the [`Report`]. It is
//! deliberately not a per-file callback: several of the shell gates this crate
//! replaces answer a whole-program question — *is every decision subject filed
//! by some pass*, *does one resolver own this verdict* — and a per-file trait
//! would make those the exception rather than the ordinary case. The corpus is
//! walked and parsed once either way, which is where the cost was.

use proc_macro2::TokenTree;
use syn::visit::{self, Visit};
use syn::{Expr, ImplItem, Item, Lit};

use crate::axle_corpus::AxleCorpus;
use crate::corpus::Corpus;
use crate::report::{Report, Rule};

pub mod address_space_outside_kernel;
pub mod alloca_outside_entry;
pub mod bare_id;
pub mod blocker_has_a_producer;
mod comments;
pub mod confine;
pub mod dead_ssot_entry;
pub mod diag_message_inline;
pub mod env_cache_shape;
pub mod env_read_is_primed;
pub mod file_length;
pub mod handle_slot_arity;
pub mod hir_fact_call_in_codegen;
pub mod hir_fields;
pub mod hir_module_direction;
pub mod hir_shape_free_fn_in_sema;
pub mod hir_visit_in_codegen;
pub mod hir_walker_in_codegen;
pub mod inkwell_does_not_grow;
pub mod inline_symbol_literal;
pub mod inline_threshold;
pub mod int_to_ptr_sites;
pub mod kind_match_outside_dispatcher;
mod module_graph;
pub mod no_dummy_span;
pub mod no_panic_family;
pub mod no_process_pointer;
pub mod no_std_in_runtime_leaf;
pub mod no_temporal_marker;
pub mod no_typeid_zero;
pub mod no_unwrap;
pub mod raw_builder_in_codegen;
pub mod raw_cond_br_outside_region;
pub mod raw_llvm_handle_in_codegen;
mod runtime_attr_bodies;
pub mod runtime_attr_claim;
pub mod runtime_module_cycle;
pub mod scope;
pub mod single_libc_binding;
pub mod static_fn_self_arg;
pub mod structure;
pub mod subject_has_a_producer;
pub mod synth_fn_outside_region;
pub mod unsupported_ratchet;
pub mod vestigial_handle;

/// One invariant, checked over the parsed Rust corpus.
pub trait Pass {
    fn rule(&self) -> Rule;
    fn run(&self, corpus: &Corpus, report: &mut Report);
}

/// One invariant, checked over the parsed `.axle` corpus.
///
/// A separate trait rather than one corpus holding both, because the two are
/// different languages: a rule about `.axle` has nothing to say about a `.rs`
/// file and asking it anyway would be asking it of a tree it cannot read. The
/// report and the rule namespace are shared, so a reader still sees one list.
pub trait AxlePass {
    fn rule(&self) -> Rule;
    fn run(&self, corpus: &AxleCorpus, report: &mut Report);
}

/// Every `.axle` pass, in report order.
pub fn all_axle() -> Vec<Box<dyn AxlePass>> {
    vec![
        Box::new(vestigial_handle::VestigialHandle),
        Box::new(single_libc_binding::SingleLibcBinding),
    ]
}

/// Every pass, in report order.
///
/// The confinement table's rows are appended as passes of their own, so
/// `--rule` names each invariant rather than the family.
pub fn all() -> Vec<Box<dyn Pass>> {
    let mut passes: Vec<Box<dyn Pass>> = vec![
        Box::new(no_unwrap::NoUnwrap),
        Box::new(alloca_outside_entry::AllocaOutsideEntry),
        Box::new(inline_threshold::InlineThreshold),
        Box::new(unsupported_ratchet::UnsupportedRatchet),
        Box::new(subject_has_a_producer::SubjectHasAProducer),
        Box::new(blocker_has_a_producer::BlockerHasAProducer),
        Box::new(env_read_is_primed::EnvReadIsPrimed),
        Box::new(env_cache_shape::EnvCacheShape),
        Box::new(no_std_in_runtime_leaf::NoStdInRuntimeLeaf),
        Box::new(no_temporal_marker::NoTemporalMarker),
        Box::new(no_process_pointer::NoProcessPointer),
        Box::new(file_length::FileLength),
        Box::new(no_panic_family::NoPanicFamily),
        Box::new(kind_match_outside_dispatcher::KindMatchOutsideDispatcher),
        Box::new(hir_visit_in_codegen::HirVisitInCodegen),
        Box::new(hir_walker_in_codegen::HirWalkerInCodegen),
        Box::new(hir_fact_call_in_codegen::HirFactCallInCodegen),
        Box::new(inline_symbol_literal::InlineSymbolLiteral),
        Box::new(int_to_ptr_sites::IntToPtrSites),
        Box::new(no_dummy_span::NoDummySpan),
        Box::new(no_typeid_zero::NoTypeIdZero),
        Box::new(bare_id::BareId),
        Box::new(static_fn_self_arg::StaticFnSelfArg),
        Box::new(diag_message_inline::DiagMessageInline),
        Box::new(structure::HandwrittenHirFunction),
        Box::new(structure::EmitStateMirror),
        Box::new(structure::PanickingDowncast),
        Box::new(structure::TestModuleIsLast),
        Box::new(raw_cond_br_outside_region::RawCondBrOutsideRegion),
        Box::new(address_space_outside_kernel::AddressSpaceOutsideKernel),
        Box::new(raw_llvm_handle_in_codegen::RawLlvmHandleInCodegen),
        Box::new(synth_fn_outside_region::SynthFnOutsideRegion),
        Box::new(inkwell_does_not_grow::InkwellDoesNotGrow),
        Box::new(raw_builder_in_codegen::RawBuilderInCodegen),
        Box::new(dead_ssot_entry::DeadSsotEntry),
        Box::new(runtime_attr_claim::RuntimeAttrClaim),
        Box::new(runtime_module_cycle::RuntimeModuleCycle::new()),
        Box::new(hir_module_direction::HirModuleDirection::new()),
        Box::new(hir_shape_free_fn_in_sema::HirShapeFreeFnInSema::new()),
        Box::new(handle_slot_arity::HandleSlotArity),
    ];
    passes.extend(
        confine::TABLE
            .iter()
            .map(|row| Box::new(confine::Confined { row }) as Box<dyn Pass>),
    );
    passes
}

/// `true` when these attributes gate the item out of every non-test build.
///
/// `#[test]`, `#[bench]`, `#[cfg(test)]` and `#[cfg(all(test, …))]` — each of
/// which exists only while the test harness is compiled.
///
/// **`any(test, …)` is deliberately not one of them.**
/// `#[cfg(any(test, debug_assertions))]` compiles into every `dev` build of
/// the crate, so its contents are production code and the
/// code beside it is not "after the test module". Scanning the predicate for
/// the word `test` answers otherwise, which is a name read in place of a
/// meaning — the same fault a text scanner makes, one level up.
pub fn is_test_gated(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        if a.path().is_ident("test") || a.path().is_ident("bench") {
            return true;
        }
        if !a.path().is_ident("cfg") {
            return false;
        }
        a.meta
            .require_list()
            .is_ok_and(|l| predicate_is_test_only(l.tokens.clone()))
    })
}

/// `true` when a `cfg` predicate holds only under `test`.
///
/// Read structurally: a bare `test`, or an `all(…)` one of whose operands is.
/// An `any(…)` is false by construction — it holds when any operand does, and
/// the others are ordinary build configurations.
fn predicate_is_test_only(tokens: proc_macro2::TokenStream) -> bool {
    let toks: Vec<proc_macro2::TokenTree> = tokens.into_iter().collect();
    match toks.as_slice() {
        [TokenTree::Ident(i)] => i == "test",
        [TokenTree::Ident(head), TokenTree::Group(g)] if head == "all" => {
            split_top_level(g.stream())
                .into_iter()
                .any(predicate_is_test_only)
        }
        _ => false,
    }
}

/// A comma-separated token stream, split at the top level.
fn split_top_level(tokens: proc_macro2::TokenStream) -> Vec<proc_macro2::TokenStream> {
    let mut out = Vec::new();
    let mut current = Vec::new();
    for t in tokens {
        match &t {
            TokenTree::Punct(p) if p.as_char() == ',' => {
                out.push(current.drain(..).collect());
            }
            _ => current.push(t),
        }
    }
    if !current.is_empty() {
        out.push(current.into_iter().collect());
    }
    out
}

/// The 1-based source line a span starts on.
///
/// `proc-macro2`'s `span-locations` feature is what makes this answer anything
/// but zero; the manifest enables it and says why.
pub fn line_of(span: proc_macro2::Span) -> usize {
    span.start().line
}

/// The variants of the `enum` named `enum_name`, declared in the file whose
/// path contains `definition`, with the line each is declared at.
///
/// `None` when the file or the enum is not found, and when the enum parses to
/// no variant. A producer rule reads its subject list from here, so an empty
/// reading is itself a finding: it would pass that rule over every variant at
/// once.
pub fn enum_variants(
    corpus: &Corpus,
    definition: &str,
    enum_name: &str,
) -> Option<(std::path::PathBuf, Vec<(String, usize)>)> {
    let file = corpus.production().find(|f| {
        f.path
            .to_string_lossy()
            .replace('\\', "/")
            .contains(definition)
    })?;
    let variants: Vec<(String, usize)> = file
        .ast
        .items
        .iter()
        .filter(|i| !item_is_test_gated(i))
        .find_map(|i| match i {
            Item::Enum(e) if e.ident == enum_name => Some(e),
            _ => None,
        })?
        .variants
        .iter()
        .map(|v| (v.ident.to_string(), line_of(v.ident.span())))
        .collect();
    (!variants.is_empty()).then_some((file.path.clone(), variants))
}

pub fn item_is_test_gated(item: &syn::Item) -> bool {
    match item {
        Item::Mod(m) => is_test_gated(&m.attrs),
        Item::Fn(f) => is_test_gated(&f.attrs),
        Item::Impl(i) => is_test_gated(&i.attrs),
        Item::Const(c) => is_test_gated(&c.attrs),
        Item::Static(s) => is_test_gated(&s.attrs),
        Item::Struct(s) => is_test_gated(&s.attrs),
        Item::Enum(e) => is_test_gated(&e.attrs),
        Item::Trait(t) => is_test_gated(&t.attrs),
        Item::Use(u) => is_test_gated(&u.attrs),
        _ => false,
    }
}

pub fn impl_item_is_test_gated(item: &syn::ImplItem) -> bool {
    match item {
        ImplItem::Fn(f) => is_test_gated(&f.attrs),
        ImplItem::Const(c) => is_test_gated(&c.attrs),
        _ => false,
    }
}

/// `true` when a call's callee path ends in the given segments.
///
/// `Span::dummy()`, `axle_diagnostics::Span::dummy()` and a `use`-shortened
/// `dummy()` off an imported `Span` are the same construction; matching the
/// tail is what makes the qualification a spelling rather than a hole.
pub fn call_path_ends_with(call: &syn::ExprCall, tail: &[&str]) -> bool {
    let Expr::Path(p) = &*call.func else {
        return false;
    };
    let segs = &p.path.segments;
    if segs.len() < tail.len() {
        return false;
    }
    segs.iter()
        .skip(segs.len() - tail.len())
        .zip(tail)
        .all(|(s, want)| s.ident == *want)
}

/// `true` when an expression is exactly the given integer literal.
pub fn is_int_literal(expr: &syn::Expr, want: u64) -> bool {
    let Expr::Lit(l) = expr else {
        return false;
    };
    let Lit::Int(i) = &l.lit else {
        return false;
    };
    i.base10_parse::<u64>().is_ok_and(|v| v == want)
}

/// A walk that reports every free call a predicate accepts, skipping test items.
///
/// Several rules are "this construction does not belong here" and differ only
/// in which construction. Sharing the traversal keeps the test-gating decision
/// in one place rather than re-derived per rule.
pub struct CallWalk<F> {
    accept: F,
    pub out: Vec<(usize, String)>,
}

impl<F: FnMut(&syn::ExprCall) -> Option<String>> CallWalk<F> {
    pub fn new(accept: F) -> Self {
        Self {
            accept,
            out: Vec::new(),
        }
    }
}

impl<'ast, F: FnMut(&syn::ExprCall) -> Option<String>> Visit<'ast> for CallWalk<F> {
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

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let Some(found) = (self.accept)(call) {
            let line = match &*call.func {
                Expr::Path(p) => p
                    .path
                    .segments
                    .last()
                    .map(|s| line_of(s.ident.span()))
                    .unwrap_or(0),
                _ => 0,
            };
            self.out.push((line, found));
        }
        visit::visit_expr_call(self, call);
    }
}
