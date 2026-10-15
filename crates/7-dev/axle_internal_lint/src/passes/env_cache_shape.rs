//! The environment seam hands out caches, never a bare read.
//!
//! Whether a reader caches is a property of flow, and no rule can decide it
//! from a call site: a reader that re-queries the environment on every call
//! looks, to a pass, exactly like one that caches. So the rule moves from the
//! flow to the **shape**, the way the repository holds a frozen table:
//!
//! 1. The seam (`ffi/os_env.rs`) declares no `pub` function named after a bare
//!    read. Its two queries are private; the only way in is a cache type, so a
//!    reader cannot be written without one.
//! 2. A cache type (`Cached`, `CachedText`) is built in a `static` and nowhere
//!    else. A cache that is a local, a field or a `const` is a fresh, empty one
//!    on every use, which is a bare read with extra steps. A `thread_local!` is
//!    refused too: its body is tokens, so it is read as tokens, and a cache per
//!    thread is empty on each thread that first asks.
//!
//! The runtime's other environment seam, `ffi/process_env/`, is outside this
//! rule by design: it serves arbitrary names whenever the program asks and
//! stays sound by refusing a write once a thread exists, not by priming.
//!
//! Both halves report under the same rule as the call-site pass in
//! [`super::env_read_is_primed`]: they are the same invariant — the
//! environment is read once, before any thread exists — held from the two
//! sides it can be broken from.
//!
//! Each half also refuses when the seam stops declaring a name it reads: a
//! renamed query or cache type would otherwise leave that half looking at
//! nothing while reporting nothing.

use std::collections::BTreeSet;

use syn::visit::{self, Visit};

use super::env_read_is_primed::{slash_path, RUNTIME, SEAM};
use super::{call_path_ends_with, impl_item_is_test_gated, item_is_test_gated, line_of, Pass};
use crate::corpus::{Corpus, SourceFile};
use crate::report::{Finding, Report, Rule};

pub struct EnvCacheShape;

/// The queries the seam keeps private.
const BARE_READERS: &[&str] = &["is_set", "read_ascii"];

/// The seam's cache types.
const CACHE_TYPES: &[&str] = &["Cached", "CachedText"];

/// The macro that declares a per-thread `static`.
const THREAD_LOCAL: &str = "thread_local";

impl Pass for EnvCacheShape {
    fn rule(&self) -> Rule {
        Rule::EnvReadIsNotPrimed
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        let found = corpus
            .production()
            .find(|f| f.crate_name() == Some(RUNTIME) && slash_path(f).contains(SEAM));
        let Some(seam) = found else {
            report.push(Finding {
                rule: Rule::EnvReadIsNotPrimed,
                file: SEAM.into(),
                line: 0,
                found: "the environment seam was not read".to_string(),
                remedy: "this rule holds that the seam offers no bare read; without \
                         the file it holds nothing"
                    .to_string(),
            });
            return;
        };
        self.seam_offers_no_bare_read(seam, report);
        self.caches_live_in_statics(corpus, seam, report);
    }
}

impl EnvCacheShape {
    /// Half 1 — no `pub` function of the seam is a bare read, and the seam still
    /// declares each query this half looks for.
    fn seam_offers_no_bare_read(&self, seam: &SourceFile, report: &mut Report) {
        let declared = seam_function_names(seam);
        for name in BARE_READERS {
            if !declared.contains(*name) {
                report.push(Finding {
                    rule: Rule::EnvReadIsNotPrimed,
                    file: seam.path.clone(),
                    line: 0,
                    found: format!("the seam no longer declares the query `{name}`"),
                    remedy: "this half reads the seam for the queries that must stay \
                             private; a renamed or removed one leaves it looking at \
                             nothing, so point `BARE_READERS` at the name the seam \
                             now offers, or restore it"
                        .to_string(),
                });
            }
        }
        for item in &seam.ast.items {
            let syn::Item::Fn(function) = item else {
                continue;
            };
            let name = function.sig.ident.to_string();
            let offered = !matches!(function.vis, syn::Visibility::Inherited);
            if item_is_test_gated(item) || !offered || !BARE_READERS.contains(&name.as_str()) {
                continue;
            }
            report.push(Finding {
                rule: Rule::EnvReadIsNotPrimed,
                file: seam.path.clone(),
                line: line_of(function.sig.ident.span()),
                found: format!("the seam offers a bare read: `{name}`"),
                remedy: "keep the query private and reach it through a cache type \
                         (`Cached`, `CachedText`) — a reader that can call the query \
                         directly can forget to cache"
                    .to_string(),
            });
        }
    }

    /// Half 2 — every cache is built in a `static`, and the seam still declares
    /// each cache type this half looks for.
    fn caches_live_in_statics(&self, corpus: &Corpus, seam: &SourceFile, report: &mut Report) {
        let declared = seam_type_names(seam);
        for cache in CACHE_TYPES {
            if !declared.contains(*cache) {
                report.push(Finding {
                    rule: Rule::EnvReadIsNotPrimed,
                    file: seam.path.clone(),
                    line: 0,
                    found: format!("the seam no longer declares the cache type `{cache}`"),
                    remedy: "this half reads the seam's cache types by name; a renamed \
                             or removed one leaves it looking at nothing, so point \
                             `CACHE_TYPES` at the name the seam now offers, or restore it"
                        .to_string(),
                });
            }
        }
        for file in corpus.production() {
            if file.crate_name() != Some(RUNTIME) {
                continue;
            }
            let mut builds = CacheBuilds { out: Vec::new() };
            visit::visit_file(&mut builds, &file.ast);
            for (line, found) in builds.out {
                report.push(Finding {
                    rule: Rule::EnvReadIsNotPrimed,
                    file: file.path.clone(),
                    line,
                    found,
                    remedy: "declare the cache as a `static` of the reader that asks: \
                             built anywhere else it is empty again on the next call, \
                             and the reader queries the environment every time"
                        .to_string(),
                });
            }
        }
    }
}

/// The names the seam declares at its top level, test-gated items excluded.
fn seam_function_names(seam: &SourceFile) -> BTreeSet<String> {
    seam.ast
        .items
        .iter()
        .filter(|item| !item_is_test_gated(item))
        .filter_map(|item| match item {
            syn::Item::Fn(function) => Some(function.sig.ident.to_string()),
            _ => None,
        })
        .collect()
}

/// The type names the seam declares at its top level — where its cache types
/// live — test-gated items excluded.
fn seam_type_names(seam: &SourceFile) -> BTreeSet<String> {
    seam.ast
        .items
        .iter()
        .filter(|item| !item_is_test_gated(item))
        .filter_map(|item| match item {
            syn::Item::Struct(item) => Some(item.ident.to_string()),
            syn::Item::Enum(item) => Some(item.ident.to_string()),
            _ => None,
        })
        .collect()
}

/// Every cache type a token stream names, with its line, groups included.
fn cache_type_names(tokens: proc_macro2::TokenStream) -> Vec<(usize, String)> {
    tokens
        .into_iter()
        .flat_map(|tree| match tree {
            proc_macro2::TokenTree::Ident(ident)
                if CACHE_TYPES.iter().any(|cache| ident == *cache) =>
            {
                vec![(line_of(ident.span()), ident.to_string())]
            }
            proc_macro2::TokenTree::Group(group) => cache_type_names(group.stream()),
            _ => Vec::new(),
        })
        .collect()
}

/// Every construction of a cache type outside a `static` initialiser.
struct CacheBuilds {
    out: Vec<(usize, String)>,
}

impl<'ast> Visit<'ast> for CacheBuilds {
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

    /// The one place a cache may be built: the initialiser is not descended.
    fn visit_item_static(&mut self, _item: &'ast syn::ItemStatic) {}

    /// A `thread_local!` declares a `static` the parser never sees into (its
    /// body is tokens), and a per-thread cache is empty on every new thread —
    /// each of them queries the environment, after the window has closed.
    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        if mac.path.is_ident(THREAD_LOCAL) {
            for (line, cache) in cache_type_names(mac.tokens.clone()) {
                self.out
                    .push((line, format!("{cache} inside a `{THREAD_LOCAL}!`")));
            }
        }
        visit::visit_macro(self, mac);
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        for cache in CACHE_TYPES {
            if call_path_ends_with(call, &[*cache, "new"]) {
                let line = match &*call.func {
                    syn::Expr::Path(p) => p
                        .path
                        .segments
                        .last()
                        .map_or(0, |s| line_of(s.ident.span())),
                    _ => 0,
                };
                self.out
                    .push((line, format!("{cache}::new() outside a `static`")));
            }
        }
        visit::visit_expr_call(self, call);
    }
}
