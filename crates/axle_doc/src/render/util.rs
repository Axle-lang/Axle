//! Small render helpers: signature splitting + slug / escape utils.

use std::fmt::Write;

/// CSS class names for the syntax-coloured signature spans. Centralised
/// so a stylesheet rename is one edit here, not a sweep across every
/// `format!` site in `util.rs` / `decl.rs`.
pub(super) mod css {
    pub(in crate::render) const SIG_ID: &str = "sig-id";
    pub(in crate::render) const SIG_KW: &str = "sig-kw";
    pub(in crate::render) const SIG_TYPE: &str = "sig-type";
    pub(in crate::render) const SIG_PUNCT: &str = "sig-punct";
    pub(in crate::render) const SIG_PARAM: &str = "sig-param";
    pub(in crate::render) const SIG_BANG: &str = "sig-bang";
    pub(in crate::render) const SIG_EXC: &str = "sig-exc";
}

/// Wrap `inner` (already HTML-safe) in a `<span class="…">` of the given
/// signature CSS class — the single `<span class>` emission point shared
/// by every signature renderer.
pub(super) fn sig_span(class: &str, inner: &str) -> String {
    format!("<span class=\"{class}\">{inner}</span>")
}

/// Pieces extracted from a raw signature string so the Summary
/// table can split them into two columns.
pub(super) struct SignatureParts<'a> {
    native: bool,
    method: &'a str,
    ret_ty: &'a str,
    error_set: &'a str,
    name: String,
}

impl<'a> SignatureParts<'a> {
    pub(super) fn parse(sig: &'a str, native: bool) -> Self {
        let body = sig.strip_prefix("fn ").unwrap_or(sig);
        // The failure component of the return type is written `R ! E1, E2`;
        // ` ! ` (spaced) is the error-set marker — it never collides with
        // `!=` or prefix negation, which carry no surrounding spaces.
        let (head, error_set) = match body.find(" ! ") {
            Some(at) => (&body[..at], &body[at + " ! ".len()..]),
            None => (body, ""),
        };
        let split = match head.find(')') {
            Some(rparen) => head[rparen..].find(':').map(|c| rparen + c),
            None => None,
        };
        let (method, ret_ty) = match split {
            Some(at) => (head[..at].trim_end(), head[at + 1..].trim()),
            None => (head.trim(), ""),
        };
        let name = method.split('(').next().unwrap_or("").trim().to_string();
        Self {
            native,
            method,
            ret_ty,
            error_set,
            name,
        }
    }

    pub(super) fn modret_cell(&self) -> String {
        let mut s = String::new();
        if self.native {
            s.push_str("native ");
        }
        s.push_str(if self.ret_ty.is_empty() {
            "—"
        } else {
            self.ret_ty
        });
        s
    }

    /// The `name(params)` portion of the signature as syntax-coloured
    /// HTML — the linked method cell of a summary table. The return
    /// type sits in the adjacent modifier/type column and any `!` error
    /// set is detail-only, so both are omitted here.
    pub(super) fn method_html(&self) -> String {
        format!(
            "{}{}",
            sig_span(css::SIG_ID, &html_escape(&self.name)),
            render_params(self.param_list()),
        )
    }

    /// Return type without the leading `:` (empty when none).
    pub(super) fn ret_ty(&self) -> &str {
        self.ret_ty
    }

    /// The `(…)` parameter list as it appears in the signature.
    pub(super) fn param_list(&self) -> &str {
        match self.method.find('(') {
            Some(at) => &self.method[at..],
            None => "()",
        }
    }

    pub(super) fn anchor_seed(&self) -> String {
        if self.name == "constructor" {
            format!("ctor-{}", self.method.replace(' ', ""))
        } else {
            format!("fn-{}", self.name)
        }
    }

    /// The member declaration as syntax-coloured HTML — the name
    /// highlighted, types in the type colour, the `native` keyword and
    /// `!` error set marked. Used as the card's focal heading
    /// (javadoc / rustdoc style) so the name is never repeated as a
    /// separate title above the signature.
    pub(super) fn signature_html(&self) -> String {
        let mut s = String::new();
        if self.native {
            s.push_str(&sig_span(css::SIG_KW, "native"));
            s.push(' ');
        }
        s.push_str(&sig_span(css::SIG_ID, &html_escape(&self.name)));
        s.push_str(&render_params(self.param_list()));
        if !self.ret_ty.is_empty() {
            let _ = write!(
                s,
                "{}{}",
                sig_span(css::SIG_PUNCT, " : "),
                render_type(self.ret_ty)
            );
        }
        if !self.error_set.is_empty() {
            // The error type gets its own colour (a deeper violet than the
            // `!` marker), so it reads as an exception, not a plain type.
            let _ = write!(
                s,
                "{}{}",
                sig_span(css::SIG_BANG, " ! "),
                sig_span(css::SIG_EXC, &html_escape(self.error_set.trim()))
            );
        }
        s
    }
}

/// Wrap a type spelling in the signature type colour.
pub(super) fn render_type(ty: &str) -> String {
    sig_span(css::SIG_TYPE, &html_escape(ty.trim()))
}

/// Render a `(a : i32, m : HashMap<K, V>)` parameter list with the
/// parameter names plain and their types coloured. Commas inside
/// `<>` / `[]` / `()` don't split a parameter.
pub(super) fn render_params(param_list: &str) -> String {
    let inner = param_list
        .trim()
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        .unwrap_or("")
        .trim();
    if inner.is_empty() {
        return sig_span(css::SIG_PUNCT, "()");
    }
    let params: Vec<String> = split_top_level_commas(inner)
        .iter()
        .map(|p| render_one_param(p.trim()))
        .collect();
    format!(
        "{}{}{}",
        sig_span(css::SIG_PUNCT, "("),
        params.join(&sig_span(css::SIG_PUNCT, ", ")),
        sig_span(css::SIG_PUNCT, ")"),
    )
}

fn render_one_param(param: &str) -> String {
    match param.split_once(':') {
        Some((name, ty)) => format!(
            "{}{}{}",
            sig_span(css::SIG_PARAM, &html_escape(name.trim())),
            sig_span(css::SIG_PUNCT, " : "),
            render_type(ty),
        ),
        None => html_escape(param),
    }
}

/// Split on commas that sit at bracket depth zero, so generic / array
/// type arguments stay with their parameter.
fn split_top_level_commas(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth: i32 = 0;
    let mut start = 0;
    for (i, ch) in s.char_indices() {
        match ch {
            '<' | '[' | '(' => depth += 1,
            '>' | ']' | ')' => depth -= 1,
            ',' if depth == 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&s[start..]);
    out
}

pub(super) fn anchor_from(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_dash = false;
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    out.trim_matches('-').to_string()
}

/// Render a one-line summary for a table cell: inline `` `code` ``
/// spans become `<code>`, everything else is HTML-escaped. Summary
/// cells live inside emitted HTML, so mdBook never runs Markdown over
/// them — without this the backticks show through literally.
pub(super) fn summary_html(s: &str) -> String {
    let mut out = String::new();
    let mut buf = String::new();
    let mut in_code = false;
    for ch in s.chars() {
        if ch == '`' {
            out.push_str(&html_escape(&buf));
            buf.clear();
            out.push_str(if in_code { "</code>" } else { "<code>" });
            in_code = !in_code;
        } else {
            buf.push(ch);
        }
    }
    out.push_str(&html_escape(&buf));
    if in_code {
        out.push_str("</code>");
    }
    out
}

/// Minimal HTML escape for the text we substitute into the
/// `<table>` / `<dl>` cells. Doesn't try to handle the full
/// HTML5 entity set — just the four that break tables / cells.
pub(super) fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}
