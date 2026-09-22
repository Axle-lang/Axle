//! Confinement — a shape that may be written in one place and nowhere else.
//!
//! A dozen of this repository's invariants are the same sentence with different
//! nouns: *this call / this type / this ladder is answered at one door, and a
//! second site answering it is drift with no diagnostic*.
//!
//! So it is a **table**. A row names the shape, the crates the rule is about,
//! the files that own it, and what a reader should do instead. Adding an
//! invariant of this kind is a row; nothing else is written, so there is no
//! second pattern dialect, comment filter or spelling of the door to get wrong.
//!
//! # What a shape is, and what it is not
//!
//! Every [`Shape`] is asked of the syntax tree, which is what a text scan
//! cannot do: `write_to_file` in a doc comment explaining the rule is not a
//! call, `Visibility::Derived` in a string is not a match arm, and a receiver
//! rustfmt broke onto its own line is still the same call.
//!
//! Test code is excluded structurally — `#[cfg(test)]` guards an item, so what
//! it guards is never visited — and that is deliberate for this family: a
//! fixture that spells the shape itself and compares it against what the door
//! produces is a *check* on the door, not a second answer.

use std::collections::BTreeSet;

use syn::visit::{self, Visit};

use super::scope::{Scope, CODEGEN, CODEGEN_AND_KERNEL, SEMA};
use super::{impl_item_is_test_gated, item_is_test_gated, line_of, Pass};
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

/// What a row looks for.
pub enum Shape {
    /// A method call by one of these names, whatever the receiver —
    /// `x.write_to_file(…)`, and the same call with the receiver on the line
    /// above.
    ///
    /// The name is the whole test, which is what makes the facades free: a
    /// `memset_buffer` is not a `memset`, exactly as an `alloca_in_entry` is not
    /// an `alloca`, so nothing has to be excluded.
    MethodCall(&'static [&'static str]),
    /// A field read by one of these names, whatever the receiver — `cg.hir`,
    /// `cg.indices`, and the same read with the chain broken above or below it.
    ///
    /// Written as a field rather than as text: a line scanner needs one pattern
    /// per formatting rustfmt might choose, and reports OK over every call it
    /// failed to spell.
    ///
    /// A **write** is not a read. `self.indices = TypeIndices::compute(hir)` is
    /// the line that builds the table, and populating it is not consuming it —
    /// the difference between an assignment's two sides.
    FieldRead(&'static [&'static str]),
    /// A path ending in these segments, called or named: `TargetMachine::
    /// write_to_file`, `AddressSpace::default`. Matched right to left, so a
    /// row states only the segments that identify it.
    PathSuffix(&'static [&'static str]),
    /// A type or value named anywhere — the shape for "this crate has no
    /// business naming it at all".
    Ident(&'static str),
    /// Any identifier starting with this prefix — a family of symbols named as
    /// one, where writing each out would be a list to keep in step with the
    /// thing it names.
    IdentPrefix(&'static str),
    /// A call to `path` whose arguments hold a string literal containing one of
    /// `any_of`.
    ///
    /// The shape for "this process must not be spawned": the subject is the
    /// program named, and it is named as data, so no signature carries it.
    CallArgLiteral {
        path: &'static [&'static str],
        any_of: &'static [&'static str],
    },
    /// One `match` giving each of these path suffixes its **own arm** — a
    /// ladder resolved in full.
    ///
    /// Separate arms, because that is what a resolution is. A *projection*
    /// onto a coarser ladder collapses several rungs into one arm
    /// (`Public | File | Crate => Public`) and decides nothing new; it is the
    /// carve-out the rule has always had, and reading it as a violation is
    /// what a line scanner does when the rungs happen to be spelled apart.
    DistinctMatchArms(&'static [&'static [&'static str]]),
}

/// One confinement invariant.
pub struct Confinement {
    pub rule: Rule,
    /// The crates the rule is about.
    pub scope: Scope,
    /// The shape that may be written only at the door.
    pub shape: Shape,
    /// Path fragments that own the shape. A file whose repository-relative path
    /// contains one of these is the door.
    pub doors: &'static [&'static str],
    /// What the reader should do instead.
    pub remedy: &'static str,
}

/// A row, as a pass. One per row so `--rule` can name each invariant and a
/// report reads as the rule that was broken rather than as "confinement".
pub struct Confined(pub &'static Confinement);

impl Pass for Confined {
    fn rule(&self) -> Rule {
        self.0.rule
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        let row = self.0;
        for file in corpus.production() {
            if !row.scope.covers(file) {
                continue;
            }
            let path = file.path.to_string_lossy().replace('\\', "/");
            if row.doors.iter().any(|d| path.contains(d)) {
                continue;
            }
            for (line, found) in found_in(&row.shape, file) {
                report.push(Finding {
                    rule: row.rule,
                    file: file.path.clone(),
                    line,
                    found,
                    remedy: row.remedy.to_string(),
                });
            }
        }
    }
}

/// Every site in `file` matching `shape`, as `(line, what was written)`.
fn found_in(shape: &Shape, file: &crate::corpus::SourceFile) -> Vec<(usize, String)> {
    let mut walk = Walk {
        shape,
        out: Vec::new(),
    };
    walk.visit_file(&file.ast);
    walk.out
}

struct Walk<'a> {
    shape: &'a Shape,
    out: Vec<(usize, String)>,
}

impl Walk<'_> {
    /// Whether `path`'s last segments are `want`, and the rendered name if so.
    fn path_matches(path: &syn::Path, want: &[&str]) -> Option<String> {
        let segs: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
        if segs.len() < want.len() {
            return None;
        }
        let tail = &segs[segs.len() - want.len()..];
        (tail.iter().zip(want).all(|(a, b)| a == b)).then(|| want.join("::"))
    }

    fn note_path(&mut self, path: &syn::Path) {
        match self.shape {
            Shape::PathSuffix(want) => {
                if let Some(found) = Self::path_matches(path, want) {
                    let line = path.segments.last().map_or(0, |s| line_of(s.ident.span()));
                    self.out.push((line, found));
                }
            }
            Shape::Ident(name) => {
                for seg in &path.segments {
                    if seg.ident == name {
                        self.out
                            .push((line_of(seg.ident.span()), (*name).to_string()));
                    }
                }
            }
            Shape::IdentPrefix(prefix) => {
                for seg in &path.segments {
                    let name = seg.ident.to_string();
                    if name.starts_with(prefix) {
                        self.out.push((line_of(seg.ident.span()), name));
                    }
                }
            }
            Shape::MethodCall(_)
            | Shape::FieldRead(_)
            | Shape::DistinctMatchArms(_)
            | Shape::CallArgLiteral { .. } => {}
        }
    }
}

impl<'ast> Visit<'ast> for Walk<'_> {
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

    fn visit_expr_assign(&mut self, assign: &'ast syn::ExprAssign) {
        if matches!(self.shape, Shape::FieldRead(_)) {
            // The target is written, not read. Its own receiver still is —
            // `a.b.c = x` reads `a.b` — so the descent skips only the outermost
            // field of the left-hand side.
            if let syn::Expr::Field(f) = &*assign.left {
                self.visit_expr(&f.base);
            } else {
                self.visit_expr(&assign.left);
            }
            self.visit_expr(&assign.right);
            return;
        }
        visit::visit_expr_assign(self, assign);
    }

    fn visit_expr_field(&mut self, field: &'ast syn::ExprField) {
        if let Shape::FieldRead(names) = self.shape {
            if let syn::Member::Named(id) = &field.member {
                if let Some(name) = names.iter().find(|n| id == *n) {
                    self.out.push((line_of(id.span()), format!(".{name}")));
                }
            }
        }
        visit::visit_expr_field(self, field);
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let Shape::CallArgLiteral { path, any_of } = self.shape {
            if let syn::Expr::Path(p) = &*call.func {
                if Self::path_matches(&p.path, path).is_some() {
                    let mut lits = LitStrings { out: Vec::new() };
                    for arg in &call.args {
                        lits.visit_expr(arg);
                    }
                    for (line, text) in lits.out {
                        if let Some(hit) = any_of.iter().find(|n| text.contains(**n)) {
                            self.out
                                .push((line, format!("{}(\"…{hit}…\")", path.join("::"))));
                        }
                    }
                }
            }
        }
        visit::visit_expr_call(self, call);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if let Shape::MethodCall(names) = self.shape {
            if let Some(name) = names.iter().find(|n| call.method == **n) {
                self.out
                    .push((line_of(call.method.span()), format!(".{name}(…)")));
            }
        }
        visit::visit_expr_method_call(self, call);
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        self.note_path(path);
        visit::visit_path(self, path);
    }

    fn visit_expr_match(&mut self, m: &'ast syn::ExprMatch) {
        if let Shape::DistinctMatchArms(sets) = self.shape {
            let mut covered: BTreeSet<usize> = BTreeSet::new();
            for arm in &m.arms {
                // One arm, one rung. An or-pattern naming several is the
                // projection, and it covers none of them for this purpose.
                if matches!(arm.pat, syn::Pat::Or(_)) {
                    continue;
                }
                let mut named: Vec<usize> = Vec::new();
                let mut w = PatPaths { out: Vec::new() };
                w.visit_pat(&arm.pat);
                for path in &w.out {
                    for (i, want) in sets.iter().enumerate() {
                        if Self::path_matches(path, want).is_some() {
                            named.push(i);
                        }
                    }
                }
                if let [one] = named[..] {
                    covered.insert(one);
                }
            }
            if covered.len() == sets.len() {
                let line = m
                    .arms
                    .first()
                    .map_or(0, |a| line_of(syn::spanned::Spanned::span(&a.pat)));
                self.out.push((
                    line,
                    format!("a `match` resolving all {} rungs", sets.len()),
                ));
            }
        }
        visit::visit_expr_match(self, m);
    }
}

/// The confinement table — one row per invariant of this family.
pub const TABLE: &[Confinement] = &[
    Confinement {
        rule: Rule::ObjectEmitOutsideDoor,
        scope: CODEGEN_AND_KERNEL,
        shape: Shape::MethodCall(&["write_to_file"]),
        doors: &["axle_codegen_kernel/src/emit.rs"],
        remedy: "emit through `axle_codegen_kernel::machine::verify_and_write`, or — \
                 from axle_codegen — through `binary::write_module`. A module written \
                 without that verification produces an object the linker accepts and \
                 the program does not survive, with no diagnostic naming either",
    },
    Confinement {
        rule: Rule::VisibilityResolvedTwice,
        scope: SEMA,
        shape: Shape::DistinctMatchArms(&[
            &["Visibility", "Derived"],
            &["Visibility", "File"],
            &["Visibility", "Crate"],
        ]),
        doors: &[
            // The resolver itself, which is the point.
            "hir_builder/visibility/",
            // The refusal's wording: it names each rung to say who *is*
            // admitted, which is prose about a verdict already reached.
            "error/msg/access.rs",
        ],
        remedy: "route the question through `hir_builder::visibility::is_visible_here`, \
                 which answers it once for a field and a method alike. Two readings of \
                 the ladder make a member reachable through one kind of access and \
                 refused through the other, with nothing red to say so",
    },
    Confinement {
        rule: Rule::LldReachedOutsideDoor,
        scope: CODEGEN_AND_KERNEL,
        shape: Shape::IdentPrefix("axle_lld_link_"),
        doors: &["axle_codegen_kernel/src/lld.rs"],
        remedy: "link through `axle_codegen_kernel::machine::lld_link`. Reaching the \
                 shim directly skips the poison flag that stops a second link running \
                 on state LLD has already declared spent — an image nothing reports as \
                 suspect",
    },
    Confinement {
        rule: Rule::LinkerSpawnedAsSubprocess,
        scope: CODEGEN_AND_KERNEL,
        shape: Shape::CallArgLiteral {
            path: &["Command", "new"],
            // `cc` / `gcc` / `clang` are deliberately absent: that driver is not
            // a linker, it is what supplies `crt1.o`, the dynamic loader and the
            // sysroot search paths, none of which this compiler synthesises.
            any_of: &["lld-link", "ld.lld"],
        },
        doors: &["axle_codegen_kernel/src/lld.rs"],
        remedy: "LLD is linked into this compiler; call it through \
                 `axle_codegen_kernel::machine::lld_link`. Spawning it puts `lld-link` \
                 back on the user's PATH as a requirement, which is the whole thing the \
                 in-process link removes",
    },
    Confinement {
        rule: Rule::BulkWriteOutsideFacade,
        scope: CODEGEN,
        shape: Shape::MethodCall(&["memset", "memcpy", "memmove"]),
        doors: &["hir_codegen/ctx/llvm_helpers.rs"],
        remedy: "emit it through `ProgramCodegen::memset_buffer` / `memcpy_buffer` / \
                 `memmove_buffer`, which drop the value caches the write invalidates. \
                 A load cached before the write otherwise answers from memory the write \
                 has already moved — a wrong value, with nothing red",
    },
    Confinement {
        rule: Rule::HirReadOutsideReadingSurface,
        scope: CODEGEN,
        // `.indices` is the HIR pre-indexed: `TypeIndices` is computed from the
        // same program and holds the class member registry, so a lowerer opening
        // one of its maps is deciding exactly what the rule forbids.
        shape: Shape::FieldRead(&["hir", "indices"]),
        doors: &[
            // The reading surface itself; this IS the home.
            "hir_codegen/read/",
            // The addressing layer `read/` is built on: `current_fn` / `type_def`
            // answer *which node*, `read/` answers *what it says*. A
            // bounds-checked lookup is not a decision.
            "hir_codegen/ctx/resolve.rs",
        ],
        remedy: "every fact codegen consumes was stamped by an `axle_sema` pass \
                 (CONV-001). Add a reader to `hir_codegen/read/` named after the fact \
                 and call it from the lowerer, so the fact has one reader. A read that \
                 would have to COMPUTE something is a decision, and belongs in sema",
    },
];

/// Every path named inside one pattern.
struct PatPaths {
    out: Vec<syn::Path>,
}

impl<'ast> Visit<'ast> for PatPaths {
    fn visit_path(&mut self, path: &'ast syn::Path) {
        self.out.push(path.clone());
        visit::visit_path(self, path);
    }
}

/// Every string literal inside one expression, with its line.
struct LitStrings {
    out: Vec<(usize, String)>,
}

impl<'ast> Visit<'ast> for LitStrings {
    fn visit_lit_str(&mut self, lit: &'ast syn::LitStr) {
        self.out.push((line_of(lit.span()), lit.value()));
    }
}
