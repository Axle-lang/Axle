//! Doc-comment tag parser + tag-list rendering.

use super::util::html_escape;
use std::fmt::Write;

/// A parsed `///` doc block.
///
/// The first contiguous run of lines (until the first `@tag` line)
/// becomes [`Self::description`] — joined with single newlines so
/// Markdown handles the prose / paragraph breaks. Each subsequent
/// `@tag arg rest...` line populates the matching field; an
/// unrecognised `@tag` falls through as an "other tag" displayed
/// verbatim.
#[derive(Default)]
pub(super) struct DocBlock {
    pub(super) description: String,
    pub(super) params: Vec<(String, String)>,
    pub(super) returns: Option<String>,
    pub(super) throws: Vec<(String, String)>,
    pub(super) see: Vec<String>,
    pub(super) since: Option<String>,
    pub(super) deprecated: Option<String>,
    pub(super) other: Vec<(String, String)>,
}

impl DocBlock {
    pub(super) fn parse(lines: &[String]) -> Self {
        let mut block = Self::default();
        let mut desc = String::new();
        let mut in_tags = false;
        // Tag-continuation accumulator: tag bodies can span
        // multiple lines until the next `@tag` or blank line. We
        // commit on each tag boundary.
        let mut current: Option<(String, String, String)> = None;

        for raw in lines {
            let line = raw.as_str();
            let trimmed = line.trim_start();
            if let Some(rest) = trimmed.strip_prefix('@') {
                // Commit any in-progress tag.
                if let Some((tag, arg, body)) = current.take() {
                    block.push_tag(&tag, &arg, body.trim());
                }
                in_tags = true;
                // Split tag from rest: `@param foo blah` →
                // tag="param", rest="foo blah".
                let mut iter = rest.splitn(2, char::is_whitespace);
                let tag = iter.next().unwrap_or("").to_string();
                let payload = iter.next().unwrap_or("").trim();
                // For tags that take a leading name (@param,
                // @throws, @exception) split a second time.
                let (arg, body) = match tag.as_str() {
                    "param" | "throws" | "exception" => {
                        let mut p = payload.splitn(2, char::is_whitespace);
                        let arg = p.next().unwrap_or("").to_string();
                        let body = p.next().unwrap_or("").trim().to_string();
                        (arg, body)
                    }
                    _ => (String::new(), payload.to_string()),
                };
                current = Some((tag, arg, body));
            } else if in_tags {
                // Continuation of the current tag's body.
                if let Some((_, _, body)) = current.as_mut() {
                    if !line.trim().is_empty() {
                        if !body.is_empty() {
                            body.push(' ');
                        }
                        body.push_str(line.trim());
                    }
                }
            } else {
                // Still in description territory.
                if !desc.is_empty() {
                    desc.push('\n');
                }
                desc.push_str(line);
            }
        }
        if let Some((tag, arg, body)) = current.take() {
            block.push_tag(&tag, &arg, body.trim());
        }
        block.description = desc.trim().to_string();
        block
    }

    fn push_tag(&mut self, tag: &str, arg: &str, body: &str) {
        match tag {
            "param" => self.params.push((arg.to_string(), body.to_string())),
            "return" | "returns" => self.returns = Some(body.to_string()),
            "throws" | "exception" => self.throws.push((arg.to_string(), body.to_string())),
            "see" => self.see.push(body.to_string()),
            "since" => self.since = Some(body.to_string()),
            "deprecated" => self.deprecated = Some(body.to_string()),
            other => self.other.push((other.to_string(), body.to_string())),
        }
    }

    /// First sentence of the description — used in summary-table cells
    /// and contents-card blurbs.
    ///
    /// A `///` description soft-wraps one line per source line, and
    /// those wraps are not semantic. We therefore flow the first
    /// paragraph (prose up to the first blank line) into a single line
    /// before locating the sentence boundary; stopping at the first
    /// physical `\n` would otherwise cut the summary mid-sentence.
    pub(super) fn first_sentence(&self) -> String {
        if self.description.is_empty() {
            return String::new();
        }
        let paragraph = self
            .description
            .split("\n\n")
            .next()
            .unwrap_or(&self.description);
        let flowed = paragraph.split_whitespace().collect::<Vec<_>>().join(" ");
        // First sentence: text up to a `.`, `?` or `!` followed by a
        // space or the paragraph end. The terminator is kept.
        let mut end = flowed.len();
        let mut prev = '\0';
        for (i, ch) in flowed.char_indices() {
            if matches!(prev, '.' | '?' | '!') && ch.is_whitespace() {
                end = i;
                break;
            }
            prev = ch;
        }
        flowed[..end].trim().to_string()
    }
}

/// Emit the `<dl class="member-tags">` block for parsed tags.
/// Skipped silently when there are no tags.
pub(super) fn render_tags(out: &mut String, doc: &DocBlock) {
    let has_any = !doc.params.is_empty()
        || doc.returns.is_some()
        || !doc.throws.is_empty()
        || !doc.see.is_empty()
        || doc.since.is_some()
        || !doc.other.is_empty();
    if !has_any {
        return;
    }
    out.push_str("\n<dl class=\"member-tags\">\n");
    if !doc.params.is_empty() {
        out.push_str("<dt>Parameters:</dt>\n");
        for (name, desc) in &doc.params {
            let _ = writeln!(
                out,
                "<dd><span class=\"tag-name\">{name}</span><span class=\"tag-sep\">—</span>{desc}</dd>",
                name = html_escape(name),
                desc = html_escape(desc),
            );
        }
    }
    if let Some(ret) = &doc.returns {
        let _ = writeln!(out, "<dt>Returns:</dt>\n<dd>{}</dd>", html_escape(ret));
    }
    if !doc.throws.is_empty() {
        out.push_str("<dt>Throws:</dt>\n");
        for (ex, desc) in &doc.throws {
            let _ = writeln!(
                out,
                "<dd><span class=\"tag-name tag-exc\">{ex}</span><span class=\"tag-sep\">—</span>{desc}</dd>",
                ex = html_escape(ex),
                desc = html_escape(desc),
            );
        }
    }
    if let Some(since) = &doc.since {
        let _ = writeln!(out, "<dt>Since:</dt>\n<dd>{}</dd>", html_escape(since));
    }
    if !doc.see.is_empty() {
        out.push_str("<dt>See Also:</dt>\n");
        for s in &doc.see {
            let _ = writeln!(out, "<dd>{}</dd>", html_escape(s));
        }
    }
    for (tag, body) in &doc.other {
        let _ = writeln!(
            out,
            "<dt>{tag}:</dt>\n<dd>{body}</dd>",
            tag = html_escape(tag),
            body = html_escape(body),
        );
    }
    out.push_str("</dl>\n");
}
