//! Class / interface / function / field rendering — the per-member
//! summary and detail blocks that make up the bulk of a module page.

use super::doc_block::{render_tags, DocBlock};
use super::util::{anchor_from, html_escape, SignatureParts};
use crate::extract::{Class, Field, Function, Interface, Visibility};
use std::fmt::Write;

pub(super) fn render_class(out: &mut String, class: &Class) {
    out.push_str("\n---\n");
    let _ = writeln!(out, "\n## class `{}{}`", class.name, class.generics);
    if !class.header.is_empty() {
        let _ = writeln!(
            out,
            "\n<div class=\"class-header\">{}</div>",
            html_escape(&class.header)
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

    if !class.constructors.is_empty() {
        render_function_summary(out, "Constructor Summary", &class.constructors);
    }
    if !class.methods.is_empty() {
        render_function_summary(out, "Method Summary", &class.methods);
    }
    if !public_fields.is_empty() {
        render_field_summary(out, &public_fields);
    }

    if !class.constructors.is_empty() {
        render_function_detail(out, "Constructor Detail", &class.constructors);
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

pub(super) fn render_interface(out: &mut String, iface: &Interface) {
    out.push_str("\n---\n");
    let _ = writeln!(out, "\n## interface `{}{}`", iface.name, iface.generics);
    if !iface.header.is_empty() {
        let _ = writeln!(
            out,
            "\n<div class=\"class-header\">{}</div>",
            html_escape(&iface.header)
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
    let _ = writeln!(
        out,
        "\n<h3 class=\"member-section-heading\">{}</h3>",
        html_escape(title)
    );
    out.push_str("<table class=\"member-summary\">\n");
    out.push_str("<thead><tr><th>Modifier and Type</th><th>Method and Description</th></tr></thead>\n<tbody>\n");
    for f in fns {
        let parts = SignatureParts::parse(&f.signature, f.native);
        let summary = DocBlock::parse(&f.doc).first_sentence();
        let _ = writeln!(
            out,
            "<tr><td><code>{modret}</code></td><td><a href=\"#{anchor}\"><code>{method}</code></a>{desc}</td></tr>",
            modret = html_escape(&parts.modret_cell()),
            anchor = anchor_from(&parts.anchor_seed()),
            method = html_escape(parts.method_cell()),
            desc = if summary.is_empty() {
                String::new()
            } else {
                format!(
                    "<span class=\"member-desc\">{}</span>",
                    html_escape(&summary)
                )
            },
        );
    }
    out.push_str("</tbody>\n</table>\n");
}

pub(super) fn render_function_detail(out: &mut String, title: &str, fns: &[Function]) {
    let _ = writeln!(
        out,
        "\n<h3 class=\"member-section-heading\">{}</h3>",
        html_escape(title)
    );
    for f in fns {
        let parts = SignatureParts::parse(&f.signature, f.native);
        let anchor = anchor_from(&parts.anchor_seed());
        let _ = writeln!(
            out,
            "\n<div class=\"member-detail\" id=\"{anchor}\">\n\n#### {heading}\n",
            heading = parts.detail_heading()
        );
        out.push_str("\n```axle\n");
        if f.native {
            out.push_str("native ");
        }
        out.push_str(&f.signature);
        out.push_str("\n```\n");
        let doc = DocBlock::parse(&f.doc);
        if let Some(dep) = &doc.deprecated {
            let _ = writeln!(
                out,
                "\n<div class=\"deprecated-banner\">{}</div>",
                html_escape(dep)
            );
        }
        if !doc.description.is_empty() {
            let _ = writeln!(out, "\n{}", doc.description);
        } else if doc.is_empty() {
            out.push_str("\n_No documentation._\n");
        }
        render_tags(out, &doc);
        out.push_str("\n</div>\n");
    }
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
            "<tr><td><code>{ty}</code></td><td><a href=\"#{anchor}\"><code>{name}</code></a>{desc}</td></tr>",
            ty = html_escape(&f.ty),
            name = html_escape(&f.name),
            desc = if summary.is_empty() {
                String::new()
            } else {
                format!(
                    "<span class=\"member-desc\">{}</span>",
                    html_escape(&summary)
                )
            },
        );
    }
    out.push_str("</tbody>\n</table>\n");
}

fn render_field_detail(out: &mut String, fields: &[&Field]) {
    out.push_str("\n<h3 class=\"member-section-heading\">Field Detail</h3>\n");
    for f in fields {
        let anchor = anchor_from(&format!("field-{}", f.name));
        let _ = writeln!(
            out,
            "\n<div class=\"member-detail\" id=\"{anchor}\">\n\n#### `{}`\n",
            f.name
        );
        out.push_str("\n```axle\n");
        let _ = writeln!(out, "{} : {}", f.name, f.ty);
        out.push_str("```\n");
        let doc = DocBlock::parse(&f.doc);
        if !doc.description.is_empty() {
            let _ = writeln!(out, "\n{}", doc.description);
        }
        render_tags(out, &doc);
        out.push_str("\n</div>\n");
    }
}
