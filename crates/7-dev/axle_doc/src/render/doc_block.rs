//! Doc-comment tag parser.
//!
//! Splits a `///` block into its description and the `@param` /
//! `@return` / `@throws` / `@since` / `@deprecated` tags the JSON model
//! carries. Unrecognised tags (e.g. `@see`) are ignored.

/// A parsed `///` doc block.
///
/// The first contiguous run of lines (until the first `@tag` line)
/// becomes [`Self::description`] — joined with single newlines so the
/// renderer handles the prose / paragraph breaks. Each subsequent
/// `@tag arg rest...` line populates the matching field, and its body
/// keeps its line structure for the same reason the description does.
#[derive(Default)]
pub(super) struct DocBlock {
    pub(super) description: String,
    pub(super) params: Vec<(String, String)>,
    pub(super) returns: Option<String>,
    pub(super) throws: Vec<(String, String)>,
    pub(super) since: Option<String>,
    pub(super) deprecated: Option<String>,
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
                // Continuation of the current tag's body, **as written**.
                //
                // Joined with a newline and not a space, and not trimmed at
                // the front: a tag body is prose like any other, and the
                // Markdown renderer needs the line structure to tell a
                // wrapped sentence from a new paragraph, and the indent to
                // tell a bullet's continuation from a new bullet. Collapsing
                // it here destroyed that before anything could read it — no
                // stylesheet downstream could put it back.
                if let Some((_, _, body)) = current.as_mut() {
                    if !body.is_empty() {
                        body.push('\n');
                    }
                    body.push_str(line.trim_end());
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
            "since" => self.since = Some(body.to_string()),
            "deprecated" => self.deprecated = Some(body.to_string()),
            // `@see` and any unrecognised tag are not surfaced in the
            // JSON model — ignore them rather than carry dead fields.
            _ => {}
        }
    }
}
