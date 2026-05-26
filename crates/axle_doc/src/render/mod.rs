//! Markdown + HTML rendering for [`Module`] — Javadoc layout.
//!
//! mdBook accepts inline HTML, so the parts that benefit from
//! richer structure (Summary tables, member-detail cards,
//! `@param` / `@return` / `@throws` blocks) are emitted as HTML
//! and styled by `book/theme/javadoc.css`. The header / class
//! description / per-member prose stay in plain Markdown so the
//! mdbook search index picks them up.
//!
//! ## Shape per module page
//!
//! ```text
//!   Package <module-path>            (h1 + leading doc paragraph)
//!
//!   Package contents                 (package-index table)
//!     free fns | (top-level) | N
//!     class    | Random      | summary
//!     ...
//!
//!   Free functions
//!     ── Function Summary           (2-col summary table)
//!     ── Function Detail            (one .member-detail card per fn)
//!
//!   class Random                     (per-class block)
//!     extends/implements banner
//!     description
//!     ── Constructor Summary
//!     ── Method Summary
//!     ── Field Summary
//!     ── Constructor Detail         (cards)
//!     ── Method Detail              (cards)
//!     ── Field Detail               (cards)
//! ```
//!
//! ## Javadoc tags
//!
//! Doc comments may carry `@param`, `@return` / `@returns`,
//! `@throws` / `@exception`, `@see`, `@since`, `@deprecated`. The
//! [`doc_block::DocBlock`] parser splits the description from the
//! tags and renders each tag in a dedicated `<dl class="member-tags">`
//! definition list.
//!
//! Internal split:
//! - this file: module + index entry points + package index.
//! - [`decl`]: class / interface / function summary+detail / field
//!   summary+detail rendering.
//! - [`doc_block`]: `DocBlock` parser + tag-list rendering.
//! - [`util`]: signature splitting + slug / HTML-escape helpers.

mod decl;
mod doc_block;
mod util;

use crate::extract::Module;
use crate::IndexEntry;
use decl::{render_class, render_function_detail, render_function_summary, render_interface};
use doc_block::{render_tags, DocBlock};
use std::fmt::Write;
use util::{anchor_from, html_escape};

const AUTOGEN_BANNER: &str = "<!-- AUTO-GENERATED — DO NOT EDIT BY HAND. -->\n<!-- Source of truth: the canonical Axle standard library definitions. -->\n";

pub fn render_module(module: &Module) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{AUTOGEN_BANNER}");
    let _ = writeln!(out, "# Package `{}`", module.label);

    let doc = DocBlock::parse(&module.doc);
    if !doc.description.is_empty() {
        let _ = writeln!(out, "\n{}", doc.description);
    }
    render_tags(&mut out, &doc);

    render_package_index(&mut out, module);

    if !module.free_functions.is_empty() {
        let _ = writeln!(
            out,
            "\n<h2 class=\"member-section-heading\">Free functions</h2>\n"
        );
        render_function_summary(&mut out, "Function Summary", &module.free_functions);
        render_function_detail(&mut out, "Function Detail", &module.free_functions);
    }

    for class in &module.classes {
        render_class(&mut out, class);
    }
    for iface in &module.interfaces {
        render_interface(&mut out, iface);
    }

    out
}

/// Top-of-page contents at-a-glance — every class / interface /
/// free-function group with a one-line summary and an anchor jump.
fn render_package_index(out: &mut String, module: &Module) {
    let has = !module.classes.is_empty()
        || !module.interfaces.is_empty()
        || !module.free_functions.is_empty();
    if !has {
        return;
    }
    out.push_str("\n<table class=\"package-index\">\n");
    out.push_str("<thead><tr><th>Kind</th><th>Name</th><th>Summary</th></tr></thead>\n<tbody>\n");
    if !module.free_functions.is_empty() {
        let _ = writeln!(
            out,
            "<tr><td>free fns</td><td><a href=\"#free-functions\">(top-level)</a></td><td>{n} function(s)</td></tr>",
            n = module.free_functions.len()
        );
    }
    for c in &module.classes {
        let anchor = anchor_from(&format!("class-{}", c.name));
        let summary = DocBlock::parse(&c.doc).first_sentence();
        let _ = writeln!(
            out,
            "<tr><td>class</td><td><a href=\"#{anchor}\"><code>{name}{gen}</code></a></td><td>{summary}</td></tr>",
            name = html_escape(&c.name),
            gen = html_escape(&c.generics),
            summary = html_escape(&summary),
        );
    }
    for i in &module.interfaces {
        let anchor = anchor_from(&format!("interface-{}", i.name));
        let summary = DocBlock::parse(&i.doc).first_sentence();
        let _ = writeln!(
            out,
            "<tr><td>interface</td><td><a href=\"#{anchor}\"><code>{name}{gen}</code></a></td><td>{summary}</td></tr>",
            name = html_escape(&i.name),
            gen = html_escape(&i.generics),
            summary = html_escape(&summary),
        );
    }
    out.push_str("</tbody>\n</table>\n");
}

pub fn render_index(entries: &[IndexEntry]) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{AUTOGEN_BANNER}");
    out.push_str("# API reference\n\n");
    out.push_str(
        "Auto-generated from the canonical Axle standard library \
         definitions. Each module page follows a Javadoc-inspired \
         layout: a package index at the top, summary tables \
         (Constructor / Method / Field), then detail cards with each \
         declaration's full signature and parsed `@param` / `@return` \
         / `@throws` tags.\n\n\
         The reference is regenerated on every documentation build, \
         so it always matches the stdlib that shipped with your \
         `axle` binary.\n\n\
         ## Modules\n\n",
    );
    out.push_str("<table class=\"package-index\">\n");
    out.push_str("<thead><tr><th>Path</th><th></th></tr></thead>\n<tbody>\n");
    for entry in entries {
        let _ = writeln!(
            out,
            "<tr><td>package</td><td><a href=\"{slug}.html\"><code>{label}</code></a></td></tr>",
            slug = entry.slug,
            label = html_escape(&entry.label),
        );
    }
    out.push_str("</tbody>\n</table>\n");
    out
}
