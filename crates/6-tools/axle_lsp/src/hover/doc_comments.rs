//! Doc-comment recovery for the open document.
//!
//! Both documentation syntaxes are recovered from source and bound to
//! the declaration each precedes: `/** … */` blocks (skipped by the
//! lexer) via [`axle_lexer::scan_doc_blocks`], and `///` line runs via
//! [`axle_lexer::scan_line_doc_blocks`]. Hover and completion turn the
//! bound lines — description plus `@param` / `@return` / `@throws` tags
//! — into Markdown.
//!
//! Entry invariant: the verbatim document source.
//! Exit invariant: per-declaration Markdown documentation, keyed by the
//! declaration's start byte (a `HirFunction` / field / type span).

use axle_lexer::{scan_doc_blocks, scan_line_doc_blocks, DocBlock};

use super::doc_tags::{DocTag, DocTagRole};

/// Every `/** … */` block in the open document, ready to bind to a
/// declaration by byte adjacency.
pub struct DocComments {
    blocks: Vec<DocBlock>,
}

impl DocComments {
    /// Scan `source` for all doc blocks — both `/** … */` blocks and
    /// `///` line runs — sorted by start offset so the binding scan in
    /// [`Self::lines_for`] (closest preceding block wins) stays correct.
    pub fn scan(source: &str) -> Self {
        let mut blocks = scan_doc_blocks(source);
        blocks.extend(scan_line_doc_blocks(source));
        blocks.sort_by_key(|b| b.start);
        Self { blocks }
    }

    /// Markdown documentation for the declaration starting at byte
    /// `decl_start`, or `None` when no block immediately precedes it.
    pub fn markdown_for(&self, source: &str, decl_start: u32) -> Option<String> {
        let lines = self.lines_for(source, decl_start)?;
        let md = render_markdown(lines);
        (!md.is_empty()).then_some(md)
    }

    /// The `@param` `(name, description)` pairs of the doc block bound to
    /// the declaration starting at byte `decl_start`. Empty when the
    /// declaration carries no doc block, or its block declares no
    /// parameters — the caller looks each name up by the parameter's raw
    /// spelling, so order is incidental.
    pub fn params_for(&self, source: &str, decl_start: u32) -> Vec<(String, String)> {
        self.lines_for(source, decl_start)
            .map(|lines| ParsedDoc::parse(lines).params)
            .unwrap_or_default()
    }

    /// Lines of the block bound to the declaration at `decl_start`. The
    /// closest block whose gap to the declaration holds only
    /// whitespace, annotations, and modifiers wins.
    fn lines_for(&self, source: &str, decl_start: u32) -> Option<&[String]> {
        let decl = decl_start as usize;
        let mut best: Option<&DocBlock> = None;
        for block in &self.blocks {
            if block.end > decl {
                continue;
            }
            // Blocks are in source order, so a later match is closer.
            if source.get(block.end..decl).is_some_and(gap_attaches) {
                best = Some(block);
            }
        }
        best.map(|b| b.lines.as_slice())
    }
}

/// A doc block documents the declaration below it unless something that
/// ends an item sits between them: a `{`, `}`, `;`, or another block
/// close `*/`. Whitespace, annotations (`@link(…)`) and modifier keywords
/// are what a gap normally holds, but the test is the negative one.
fn gap_attaches(gap: &str) -> bool {
    !gap.contains(['{', '}', ';']) && !gap.contains("*/")
}

/// Render raw stored doc text (newline-joined cleaned lines, the form
/// the stdlib metadata carries) into hover / completion Markdown.
pub fn render_doc_text(raw: &str) -> String {
    let lines: Vec<String> = raw.lines().map(str::to_string).collect();
    render_markdown(&lines)
}

/// The `@param (name, description)` pairs parsed from raw stored doc text
/// (the form the stdlib metadata carries). Mirrors [`render_doc_text`] but
/// exposes the per-parameter bodies so signature help can bind each to its
/// slot — used for a stdlib constructor whose doc lives in the metadata,
/// not the open document.
pub fn doc_text_params(raw: &str) -> Vec<(String, String)> {
    let lines: Vec<String> = raw.lines().map(str::to_string).collect();
    ParsedDoc::parse(&lines).params
}

/// Render doc lines (description + `@tags`) into hover Markdown.
fn render_markdown(lines: &[String]) -> String {
    let parsed = ParsedDoc::parse(lines);
    let mut out = String::new();
    if !parsed.description.is_empty() {
        out.push_str(&parsed.description);
    }
    if !parsed.params.is_empty() {
        push_section(&mut out, "Parameters");
        for (name, desc) in &parsed.params {
            out.push_str(&format!("\n- `{name}`{}", dash_desc(desc)));
        }
    }
    if let Some(ret) = &parsed.returns {
        push_section(&mut out, "Returns");
        out.push_str(&format!("\n{}", ret.trim()));
    }
    if !parsed.throws.is_empty() {
        push_section(&mut out, "Throws");
        for (ty, desc) in &parsed.throws {
            out.push_str(&format!("\n- `{ty}`{}", dash_desc(desc)));
        }
    }
    out.trim().to_string()
}

fn push_section(out: &mut String, title: &str) {
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    out.push_str(&format!("**{title}**"));
}

fn dash_desc(desc: &str) -> String {
    let d = desc.trim();
    if d.is_empty() {
        String::new()
    } else {
        format!(" — {d}")
    }
}

/// Description split from the `@param` / `@return` / `@throws` tags.
#[derive(Default)]
struct ParsedDoc {
    description: String,
    params: Vec<(String, String)>,
    returns: Option<String>,
    throws: Vec<(String, String)>,
}

impl ParsedDoc {
    fn parse(lines: &[String]) -> Self {
        let mut doc = ParsedDoc::default();
        let mut desc: Vec<&str> = Vec::new();
        // Accumulator for the tag currently being read; bodies may span
        // continuation lines until the next `@tag`.
        let mut current: Option<(String, String, String)> = None;
        for line in lines {
            let trimmed = line.trim_start();
            if let Some(rest) = trimmed.strip_prefix('@') {
                doc.commit(current.take());
                current = Some(split_tag(rest));
            } else if let Some((_, _, body)) = current.as_mut() {
                if !line.trim().is_empty() {
                    if !body.is_empty() {
                        body.push(' ');
                    }
                    body.push_str(line.trim());
                }
            } else {
                desc.push(line.as_str());
            }
        }
        doc.commit(current.take());
        doc.description = desc.join("\n").trim().to_string();
        doc
    }

    fn commit(&mut self, tag: Option<(String, String, String)>) {
        let Some((tag, arg, body)) = tag else {
            return;
        };
        let body = body.trim().to_string();
        let Some(known) = DocTag::named(&tag) else {
            return;
        };
        match known.role {
            DocTagRole::Parameter => self.params.push((arg, body)),
            DocTagRole::Returns => self.returns = Some(body),
            DocTagRole::Throws => self.throws.push((arg, body)),
            DocTagRole::Informational => {}
        }
    }
}

/// Split `param name rest` into `("param", "name", "rest")`. Tags that
/// take no leading name (`return`) get an empty `arg`.
fn split_tag(rest: &str) -> (String, String, String) {
    let mut head = rest.splitn(2, char::is_whitespace);
    let tag = head.next().unwrap_or("").to_string();
    let payload = head.next().unwrap_or("").trim();
    match DocTag::named(&tag).is_some_and(DocTag::names_subject) {
        true => {
            let mut p = payload.splitn(2, char::is_whitespace);
            let arg = p.next().unwrap_or("").to_string();
            let body = p.next().unwrap_or("").trim().to_string();
            (tag, arg, body)
        }
        false => (tag, String::new(), payload.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_markdown_for_binds_block_to_following_decl() {
        let src = "/** Adds two ints.\n * @param a left\n * @return the sum */\nfn add() {}";
        let docs = DocComments::scan(src);
        let decl_start = src.find("fn add").unwrap() as u32;
        let md = docs.markdown_for(src, decl_start).expect("doc bound");
        assert!(md.contains("Adds two ints."));
        assert!(md.contains("**Parameters**"));
        assert!(md.contains("`a`"));
        assert!(md.contains("**Returns**"));
        assert!(md.contains("the sum"));
    }

    #[test]
    fn test_markdown_for_crosses_annotation() {
        let src = "/** Native alloc. */\n@link(symbol = \"x\")\nextern \"C\" fn make() : i32;";
        let docs = DocComments::scan(src);
        let decl_start = src.find("extern").unwrap() as u32;
        let md = docs.markdown_for(src, decl_start).expect("doc bound");
        assert!(md.contains("Native alloc."));
    }

    #[test]
    fn test_markdown_for_unrelated_block_not_bound() {
        // A block separated from the decl by another statement must not
        // bind.
        let src = "/** Module header. */\nlet x = 1;\nfn unrelated() {}";
        let docs = DocComments::scan(src);
        let decl_start = src.find("fn unrelated").unwrap() as u32;
        assert!(docs.markdown_for(src, decl_start).is_none());
    }
}
