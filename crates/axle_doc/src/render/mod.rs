//! Markdown + HTML rendering for [`Module`] — API-reference layout.
//!
//! mdBook accepts inline HTML, so the parts that benefit from
//! richer structure (Summary tables, member-detail cards,
//! `@param` / `@return` / `@throws` blocks) are emitted as HTML
//! and styled by `book/theme/apidoc.css`. The header / class
//! description / per-member prose stay in plain Markdown so the
//! mdbook search index picks them up.
//!
//! ## Shape per module page
//!
//! ```text
//!   .api-hero                        (eyebrow + breadcrumb title)
//!   .api-lede                        (leading description)
//!   .api-contents                    (card grid: classes / interfaces /
//!                                      free-fns group, each a jump link)
//!
//!   Free functions
//!     ── Function Summary           (2-col summary table)
//!     ── Function Detail            (one .member-detail card per fn)
//!
//!   <a id="class-Random">            (stable anchor for the contents link)
//!   ## [class badge] Random          (markdown h2, kept for the nav TOC)
//!     extends/implements banner
//!     description
//!     ── Constructor / Method / Field Summary  (tables)
//!     ── Constructor / Method / Field Detail   (cards)
//! ```
//!
//! ## Doc tags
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
//!   summary+detail rendering (with reusable row / card helpers).
//! - [`group`]: classifies free functions, routing class-construction
//!   factory shims to their class's Constructor section.
//! - [`doc_block`]: `DocBlock` parser + tag-list rendering.
//! - [`util`]: signature splitting + slug / HTML-escape helpers.

mod decl;
mod doc_block;
mod group;
mod util;

use crate::extract::Module;
use crate::IndexEntry;
use decl::{render_class, render_free_functions, render_interface};
use doc_block::{render_tags, DocBlock};
use std::fmt::Write;
use util::{anchor_from, html_escape, summary_html};

const AUTOGEN_BANNER: &str = "<!-- AUTO-GENERATED — DO NOT EDIT BY HAND. -->\n<!-- Source of truth: the canonical Axle standard library definitions. -->\n";

pub fn render_module(module: &Module) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{AUTOGEN_BANNER}");
    render_hero(&mut out, "Package", &breadcrumb(&module.label));

    let doc = DocBlock::parse(&module.doc);
    if !doc.description.is_empty() {
        let _ = writeln!(
            out,
            "\n<div class=\"api-lede\">\n\n{}\n\n</div>",
            doc.description
        );
    }
    render_tags(&mut out, &doc);

    // Route construction factory shims (`__hashmap_new_i32_i32`, …) to
    // their class's Constructor section instead of listing them as free
    // functions. The contents grid counts only the plain free fns.
    let (plain_fns, factories) =
        group::classify_free_functions(&module.free_functions, &module.classes);
    render_contents(&mut out, module, plain_fns.len());

    if !plain_fns.is_empty() {
        let _ = writeln!(
            out,
            "\n<div id=\"free-functions\" class=\"api-anchor\"></div>"
        );
        let _ = writeln!(
            out,
            "\n<h2 class=\"member-section-heading\">Free functions</h2>\n"
        );
        render_free_functions(&mut out, &plain_fns);
    }

    for class in &module.classes {
        render_class(&mut out, class, factories.get(&class.name));
    }
    for iface in &module.interfaces {
        render_interface(&mut out, iface);
    }

    out
}

/// Page hero — a small kind eyebrow above a large title. The title is
/// pre-built HTML (a breadcrumb for module pages). `eyebrow` is
/// `&'static str` by contract: it is interpolated raw (unescaped), so a
/// caller must never feed it dynamic, un-escaped user text — a string
/// literal is the only admissible source.
fn render_hero(out: &mut String, eyebrow: &'static str, title_html: &str) {
    let _ = writeln!(
        out,
        "\n<header class=\"api-hero\">\n\
         <span class=\"api-eyebrow\">{eyebrow}</span>\n\
         <h1 class=\"api-hero-title\">{title_html}</h1>\n\
         </header>"
    );
}

/// `std/collections/hashmap` → a `/`-separated breadcrumb with the
/// leaf module emphasised.
fn breadcrumb(label: &str) -> String {
    let parts: Vec<&str> = label.split('/').collect();
    let mut s = String::new();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            s.push_str("<span class=\"api-sep\">/</span>");
        }
        let class = if i + 1 == parts.len() {
            "api-crumb-leaf"
        } else {
            "api-crumb"
        };
        let _ = write!(s, "<span class=\"{class}\">{}</span>", html_escape(part));
    }
    s
}

/// Top-of-page contents — a responsive card grid linking to every
/// class / interface / free-function group, each with a kind badge and
/// a one-line summary. `free_fn_count` is the post-grouping entry count.
fn render_contents(out: &mut String, module: &Module, free_fn_count: usize) {
    let has = !module.classes.is_empty() || !module.interfaces.is_empty() || free_fn_count > 0;
    if !has {
        return;
    }
    out.push_str("\n<div class=\"api-contents\">\n");
    if free_fn_count > 0 {
        let blurb = if free_fn_count == 1 {
            "1 function".to_string()
        } else {
            format!("{free_fn_count} functions")
        };
        contents_card(
            out,
            "free-functions",
            "kind-fns",
            "functions",
            "<span class=\"api-card-name\">top-level</span>",
            &blurb,
        );
    }
    for c in &module.classes {
        let anchor = anchor_from(&format!("class-{}", c.name));
        let summary = DocBlock::parse(&c.doc).first_sentence();
        let name = format!(
            "<span class=\"api-card-name\">{}<span class=\"sig-type\">{}</span></span>",
            html_escape(&c.name),
            html_escape(&c.generics),
        );
        contents_card(
            out,
            &anchor,
            "kind-class",
            "class",
            &name,
            &summary_html(&summary),
        );
    }
    for i in &module.interfaces {
        let anchor = anchor_from(&format!("interface-{}", i.name));
        let summary = DocBlock::parse(&i.doc).first_sentence();
        let name = format!(
            "<span class=\"api-card-name\">{}<span class=\"sig-type\">{}</span></span>",
            html_escape(&i.name),
            html_escape(&i.generics),
        );
        contents_card(
            out,
            &anchor,
            "kind-interface",
            "interface",
            &name,
            &summary_html(&summary),
        );
    }
    out.push_str("</div>\n");
}

fn contents_card(
    out: &mut String,
    anchor: &str,
    kind_class: &str,
    kind_label: &str,
    name_html: &str,
    summary: &str,
) {
    // Omit the summary span entirely when a declaration carries no doc,
    // so an undocumented card collapses to badge + name instead of
    // leaving a dangling empty line.
    let summary_span = if summary.is_empty() {
        String::new()
    } else {
        format!("<span class=\"api-card-summary\">{summary}</span>")
    };
    let _ = writeln!(
        out,
        "<a class=\"api-card\" href=\"#{anchor}\">\
         <span class=\"kind {kind_class}\">{kind_label}</span>\
         {name_html}{summary_span}</a>"
    );
}

pub fn render_index(entries: &[IndexEntry]) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{AUTOGEN_BANNER}");
    render_hero(
        &mut out,
        "Standard library",
        "<span class=\"api-crumb-leaf\">API reference</span>",
    );
    out.push_str(
        "\n<div class=\"api-lede\">\n\nAuto-generated from the canonical Axle \
         standard library definitions. Every module page leads with a \
         contents grid, then summary tables and detail cards carrying \
         each declaration's syntax-coloured signature and its parsed \
         `@param` / `@return` / `@throws` tags. The reference is \
         regenerated on every documentation build, so it always matches \
         the stdlib that shipped with your `axle` binary.\n\n</div>\n",
    );
    out.push_str("\n<div class=\"api-contents\">\n");
    for entry in entries {
        let _ = writeln!(
            out,
            "<a class=\"api-card\" href=\"{slug}.html\">\
             <span class=\"kind kind-package\">package</span>\
             <span class=\"api-card-name\">{label}</span></a>",
            slug = entry.slug,
            label = html_escape(&entry.label),
        );
    }
    out.push_str("</div>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::render_module;
    use crate::extract::extract_module;

    #[test]
    fn test_render_module_routes_factories_to_constructor_section() {
        let src = "/** Header. */\n\
                   /** Make an empty map. */\n\
                   class HashMap<K, V> { constructor() { } }\n\
                   @link_name(\"a\") fn __hashmap_new_i32_i32() : HashMap<i32, i32> { return new HashMap<i32, i32>(); }\n\
                   @link_name(\"b\") fn __hashmap_new_string_f64() : HashMap<string, f64> { return new HashMap<string, f64>(); }";
        let module = extract_module("std/collections/hashmap", src).expect("extract");
        let out = render_module(&module);
        assert!(
            out.contains("Constructor Summary"),
            "factories become a Constructor section"
        );
        assert!(
            out.contains(
                "<span class=\"sig-type\">HashMap</span><span class=\"sig-type\">&lt;K, V&gt;</span>"
            ),
            "summary shows the colourised `new C<…>()` with the class name as a type, got:\n{out}"
        );
        assert!(
            out.contains("<span class=\"sig-kw\">new</span>")
                && out.contains("<span class=\"sig-type\">HashMap</span>"),
            "detail signature shows the constructed class name as a type, got:\n{out}"
        );
        assert!(
            out.contains("class=\"instantiations\""),
            "instantiation chips are rendered"
        );
        assert!(
            out.contains("HashMap&lt;string, f64&gt;"),
            "each concrete instantiation is listed"
        );
        assert!(
            !out.contains("__hashmap_new"),
            "the mangled factory name is not shown"
        );
        assert!(
            !out.contains("Free functions"),
            "no free-functions section when every fn is a factory"
        );
    }

    #[test]
    fn test_render_module_emits_param_and_return_tags() {
        let src = "/** Header. */\n\
                   /** Sums two ints.\n\
                   \x20* @param a the left addend\n\
                   \x20* @return the sum */\n\
                   fn add(a : i32, b : i32) : i32 { return a + b; }";
        let module = extract_module("std/test", src).expect("extract");
        let out = render_module(&module);
        assert!(out.contains("Parameters:"), "@param renders a tag list");
        assert!(out.contains("Returns:"), "@return renders a tag list");
        assert!(out.contains("the sum"));
        assert!(out.contains("the left addend"));
    }
}
