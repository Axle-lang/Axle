//! Small render helpers: signature splitting, and the one name the JSON
//! emitter calls to turn a doc comment into the HTML the site renders.

use super::markdown;

/// Pieces extracted from a raw signature string so the JSON emitter can
/// expose the bare name, return type and a plain-text signature.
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

    /// Return type without the leading `:` (empty when none).
    pub(super) fn ret_ty(&self) -> &str {
        self.ret_ty
    }

    /// Bare member name (`get`), no parameters or types.
    pub(super) fn name(&self) -> &str {
        &self.name
    }

    /// Whether the member is an `extern "C"` (FFI) declaration.
    pub(super) fn native(&self) -> bool {
        self.native
    }

    /// Plain-text signature for the JSON model:
    /// `set(index : i32, value : T) : T ! IndexOutOfBoundsException`.
    pub(super) fn plain_sig(&self) -> String {
        let mut s = self.method.to_string();
        if !self.ret_ty.is_empty() {
            s.push_str(" : ");
            s.push_str(self.ret_ty);
        }
        if !self.error_set.is_empty() {
            s.push_str(" ! ");
            s.push_str(self.error_set.trim());
        }
        s
    }
}

/// Render a doc-comment body to HTML — see [`super::markdown`], which owns
/// the rules.
///
/// Kept as a name of its own because every JSON field goes through it: the
/// emitter names one function for "this string is prose the site renders",
/// and what that means is decided in one place rather than at nine call
/// sites.
pub(super) fn inline_md_html(s: &str) -> String {
    markdown::doc_html(s)
}
