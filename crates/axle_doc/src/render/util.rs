//! Small render helpers: signature splitting + slug / escape utils.

/// Pieces extracted from a raw signature string so the Summary
/// table can split them into Javadoc's two columns.
pub(super) struct SignatureParts<'a> {
    native: bool,
    method: &'a str,
    ret_ty: &'a str,
    throws: &'a str,
    name: String,
}

impl<'a> SignatureParts<'a> {
    pub(super) fn parse(sig: &'a str, native: bool) -> Self {
        let body = sig.strip_prefix("fn ").unwrap_or(sig);
        let (head, throws) = match body.find(" throws ") {
            Some(at) => (&body[..at], &body[at + " throws ".len()..]),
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
            throws,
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

    pub(super) fn method_cell(&self) -> &str {
        self.method
    }

    pub(super) fn anchor_seed(&self) -> String {
        if self.name == "constructor" {
            format!("ctor-{}", self.method.replace(' ', ""))
        } else {
            format!("fn-{}", self.name)
        }
    }

    pub(super) fn detail_heading(&self) -> String {
        if self.throws.is_empty() {
            format!("`{}`", self.name)
        } else {
            format!("`{}` _throws_ `{}`", self.name, self.throws)
        }
    }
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
