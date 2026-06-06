//! Class / interface / function / field rendering — the per-member
//! summary and detail blocks that make up the bulk of a module page.

use super::doc_block::{render_tags, DocBlock};
use super::group::FactoryCtor;
use super::util::{
    anchor_from, css, html_escape, render_params, render_type, sig_span, summary_html,
    SignatureParts,
};
use crate::extract::{Class, Field, Function, Interface, Visibility};
use std::fmt::Write;

pub(super) fn render_class(out: &mut String, class: &Class, factory: Option<&FactoryCtor>) {
    let anchor = anchor_from(&format!("class-{}", class.name));
    let _ = writeln!(out, "\n<div id=\"{anchor}\" class=\"api-anchor\"></div>");
    let _ = writeln!(
        out,
        "\n## <span class=\"kind kind-class\">class</span> `{}{}`",
        class.name, class.generics
    );
    if !class.header.is_empty() {
        let _ = writeln!(
            out,
            "\n<div class=\"class-header\">{}</div>",
            inherits_html(&class.header)
        );
    }
    let doc = DocBlock::parse(&class.doc);
    if !doc.description.is_empty() {
        let _ = writeln!(out, "\n{}", doc.description);
    }
    render_tags(out, &doc);

    let public_fields: Vec<&Field> = class
        .fields
        .iter()
        .filter(|f| f.visibility == Visibility::Public)
        .collect();
    // A class is constructed either through factory shims (rendered as
    // `new C<…>()` with the supported instantiations) or its explicit
    // `constructor`. The factory, when present, subsumes the explicit
    // one so a single Constructor section is shown.
    let has_ctor = factory.is_some() || !class.constructors.is_empty();

    if has_ctor {
        render_constructor_summary(out, class, factory);
    }
    if !class.methods.is_empty() {
        render_function_summary(out, "Method Summary", &class.methods);
    }
    if !public_fields.is_empty() {
        render_field_summary(out, &public_fields);
    }

    if has_ctor {
        render_constructor_detail(out, class, factory);
    }
    if !class.methods.is_empty() {
        render_function_detail(out, "Method Detail", &class.methods);
    }
    if !public_fields.is_empty() {
        render_field_detail(out, &public_fields);
    }
    if !class.destructors.is_empty() {
        render_function_detail(out, "Destructor", &class.destructors);
    }
}

/// Render the "Free functions" Summary + Detail over the plain free
/// functions (the construction factories having been routed to their
/// class's Constructor section).
pub(super) fn render_free_functions(out: &mut String, fns: &[&Function]) {
    summary_table_open(out, "Function Summary");
    for f in fns {
        summary_row(out, f);
    }
    summary_table_close(out);
    let _ = writeln!(
        out,
        "\n<h3 class=\"member-section-heading\">Function Detail</h3>"
    );
    for f in fns {
        detail_card(out, f);
    }
}

/// Render an `extends Foo implements Bar, Baz` header with the
/// keywords marked and the type names in the type colour.
fn inherits_html(header: &str) -> String {
    let mut out = String::new();
    for token in header.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        match token {
            "extends" | "implements" => out.push_str(&sig_span(css::SIG_KW, token)),
            other => {
                let name = other.trim_end_matches(',');
                let comma = if other.ends_with(',') { "," } else { "" };
                let _ = write!(
                    out,
                    "{}{comma}",
                    sig_span(css::SIG_TYPE, &html_escape(name))
                );
            }
        }
    }
    out
}

// ── Constructor section ────────────────────────────────────────────

/// Section headings for the constructor block — used both as the table /
/// card heading and as the fallback `render_function_*` label, so a
/// rename is one edit.
const CTOR_SUMMARY_HEADING: &str = "Constructor Summary";
const CTOR_DETAIL_HEADING: &str = "Constructor Detail";

/// `new ClassName<…>(params)` as syntax-coloured HTML — the construction
/// signature shared by the constructor summary row and the detail card
/// (so the `new` / type spans and the optional generics render once).
fn ctor_signature_html(class: &Class) -> String {
    let generics = if class.generics.is_empty() {
        String::new()
    } else {
        render_type(&class.generics)
    };
    format!(
        "{} {}{generics}{params}",
        sig_span(css::SIG_KW, "new"),
        sig_span(css::SIG_TYPE, &html_escape(&class.name)),
        params = render_params(&ctor_param_list(class)),
    )
}

/// The parameter list of the class's construction signature. It comes
/// from the explicit `constructor` when one is declared (the factory
/// shims themselves are nullary entry points).
fn ctor_param_list(class: &Class) -> String {
    class
        .constructors
        .first()
        .map(|c| {
            SignatureParts::parse(&c.signature, c.native)
                .param_list()
                .to_string()
        })
        .unwrap_or_else(|| "()".to_string())
}

/// The explicit constructor's doc when present, else the factory
/// family's shared doc block.
fn constructor_doc<'a>(class: &'a Class, factory: &'a FactoryCtor) -> &'a [String] {
    match class.constructors.first() {
        Some(c) if !c.doc.is_empty() => &c.doc,
        _ => factory.doc,
    }
}

fn render_constructor_summary(out: &mut String, class: &Class, factory: Option<&FactoryCtor>) {
    let Some(factory) = factory else {
        render_function_summary(out, CTOR_SUMMARY_HEADING, &class.constructors);
        return;
    };
    summary_table_open(out, CTOR_SUMMARY_HEADING);
    let summary = DocBlock::parse(constructor_doc(class, factory)).first_sentence();
    let _ = writeln!(
        out,
        "<tr><td><code>{ret}</code></td><td><a href=\"#{anchor}\">{sig}</a>{desc}</td></tr>",
        ret = html_escape(&format!("{}{}", class.name, class.generics)),
        anchor = anchor_from(&format!("ctor-{}", class.name)),
        sig = ctor_signature_html(class),
        desc = member_desc_span(&summary),
    );
    summary_table_close(out);
}

fn render_constructor_detail(out: &mut String, class: &Class, factory: Option<&FactoryCtor>) {
    let Some(factory) = factory else {
        render_function_detail(out, CTOR_DETAIL_HEADING, &class.constructors);
        return;
    };
    let _ = writeln!(
        out,
        "\n<h3 class=\"member-section-heading\">{CTOR_DETAIL_HEADING}</h3>"
    );
    let anchor = anchor_from(&format!("ctor-{}", class.name));
    let _ = writeln!(out, "\n<div class=\"member-detail\" id=\"{anchor}\">");
    let _ = writeln!(
        out,
        "<div class=\"member-signature\">{}</div>",
        ctor_signature_html(class),
    );
    let doc = DocBlock::parse(constructor_doc(class, factory));
    if !doc.description.is_empty() {
        let _ = writeln!(out, "\n{}\n", doc.description);
    }
    render_tags(out, &doc);
    render_instantiations(out, &factory.instantiations);
    out.push_str("</div>\n");
}

/// Chip list of the concrete `(K, V)` instantiations a generic class's
/// factory supports.
fn render_instantiations(out: &mut String, instantiations: &[String]) {
    if instantiations.is_empty() {
        return;
    }
    out.push_str("\n<div class=\"instantiations\">\n");
    out.push_str("<span class=\"instantiations-label\">Instantiations</span>\n");
    for inst in instantiations {
        let _ = writeln!(out, "<code class=\"chip\">{}</code>", html_escape(inst));
    }
    out.push_str("</div>\n");
}

pub(super) fn render_interface(out: &mut String, iface: &Interface) {
    let anchor = anchor_from(&format!("interface-{}", iface.name));
    let _ = writeln!(out, "\n<div id=\"{anchor}\" class=\"api-anchor\"></div>");
    let _ = writeln!(
        out,
        "\n## <span class=\"kind kind-interface\">interface</span> `{}{}`",
        iface.name, iface.generics
    );
    if !iface.header.is_empty() {
        let _ = writeln!(
            out,
            "\n<div class=\"class-header\">{}</div>",
            inherits_html(&iface.header)
        );
    }
    let doc = DocBlock::parse(&iface.doc);
    if !doc.description.is_empty() {
        let _ = writeln!(out, "\n{}", doc.description);
    }
    render_tags(out, &doc);
    if !iface.methods.is_empty() {
        render_function_summary(out, "Method Summary", &iface.methods);
        render_function_detail(out, "Method Detail", &iface.methods);
    }
}

pub(super) fn render_function_summary(out: &mut String, title: &str, fns: &[Function]) {
    summary_table_open(out, title);
    for f in fns {
        summary_row(out, f);
    }
    summary_table_close(out);
}

/// Open a Method-Summary table under `title`. Shared with the
/// free-function grouping path so the two render identical chrome.
pub(super) fn summary_table_open(out: &mut String, title: &str) {
    let _ = writeln!(
        out,
        "\n<h3 class=\"member-section-heading\">{}</h3>",
        html_escape(title)
    );
    out.push_str("<table class=\"member-summary\">\n");
    out.push_str("<thead><tr><th>Modifier and Type</th><th>Method and Description</th></tr></thead>\n<tbody>\n");
}

pub(super) fn summary_table_close(out: &mut String) {
    out.push_str("</tbody>\n</table>\n");
}

/// One `<tr>` row in a Method / Constructor summary table.
pub(super) fn summary_row(out: &mut String, f: &Function) {
    let parts = SignatureParts::parse(&f.signature, f.native);
    let summary = DocBlock::parse(&f.doc).first_sentence();
    let _ = writeln!(
        out,
        "<tr><td><code>{modret}</code></td><td><a href=\"#{anchor}\">{method}</a>{desc}</td></tr>",
        modret = html_escape(&parts.modret_cell()),
        anchor = anchor_from(&parts.anchor_seed()),
        method = parts.method_html(),
        desc = member_desc_span(&summary),
    );
}

/// The trailing `<span class="member-desc">…</span>` shown after a
/// member name in a summary cell, or empty when there is no prose.
pub(super) fn member_desc_span(summary: &str) -> String {
    if summary.is_empty() {
        String::new()
    } else {
        format!(
            "<span class=\"member-desc\">{}</span>",
            summary_html(summary)
        )
    }
}

pub(super) fn render_function_detail(out: &mut String, title: &str, fns: &[Function]) {
    let _ = writeln!(
        out,
        "\n<h3 class=\"member-section-heading\">{}</h3>",
        html_escape(title)
    );
    for f in fns {
        detail_card(out, f);
    }
}

/// One `.member-detail` card for a single function / constructor. The
/// signature itself is the card's heading (name highlighted), so the
/// member name is never printed twice.
pub(super) fn detail_card(out: &mut String, f: &Function) {
    let parts = SignatureParts::parse(&f.signature, f.native);
    let anchor = anchor_from(&parts.anchor_seed());
    let doc = DocBlock::parse(&f.doc);
    let _ = writeln!(out, "\n<div class=\"member-detail\" id=\"{anchor}\">");
    let _ = writeln!(
        out,
        "<div class=\"member-signature\">{}</div>",
        parts.signature_html()
    );
    if let Some(dep) = &doc.deprecated {
        let _ = writeln!(
            out,
            "\n<div class=\"deprecated-banner\">{}</div>",
            html_escape(dep)
        );
    }
    if !doc.description.is_empty() {
        let _ = writeln!(out, "\n{}\n", doc.description);
    }
    render_tags(out, &doc);
    out.push_str("</div>\n");
}

fn render_field_summary(out: &mut String, fields: &[&Field]) {
    out.push_str("\n<h3 class=\"member-section-heading\">Field Summary</h3>\n");
    out.push_str("<table class=\"member-summary\">\n");
    out.push_str("<thead><tr><th>Type</th><th>Field and Description</th></tr></thead>\n<tbody>\n");
    for f in fields {
        let anchor = anchor_from(&format!("field-{}", f.name));
        let summary = DocBlock::parse(&f.doc).first_sentence();
        let _ = writeln!(
            out,
            "<tr><td><code>{ty}</code></td><td><a href=\"#{anchor}\">{name}</a>{desc}</td></tr>",
            ty = html_escape(&f.ty),
            name = sig_span(css::SIG_ID, &html_escape(&f.name)),
            desc = member_desc_span(&summary),
        );
    }
    out.push_str("</tbody>\n</table>\n");
}

fn render_field_detail(out: &mut String, fields: &[&Field]) {
    out.push_str("\n<h3 class=\"member-section-heading\">Field Detail</h3>\n");
    for f in fields {
        let anchor = anchor_from(&format!("field-{}", f.name));
        let _ = writeln!(out, "\n<div class=\"member-detail\" id=\"{anchor}\">");
        let _ = writeln!(
            out,
            "<div class=\"member-signature\">{name}{colon}{ty}</div>",
            name = sig_span(css::SIG_ID, &html_escape(&f.name)),
            colon = sig_span(css::SIG_PUNCT, " : "),
            ty = render_type(&f.ty),
        );
        let doc = DocBlock::parse(&f.doc);
        if !doc.description.is_empty() {
            let _ = writeln!(out, "\n{}\n", doc.description);
        }
        render_tags(out, &doc);
        out.push_str("</div>\n");
    }
}
