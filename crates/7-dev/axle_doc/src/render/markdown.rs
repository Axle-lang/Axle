//! The doc-comment subset of Markdown, rendered to HTML.
//!
//! Entry: the body of a `/** … */` block, framing already stripped, line
//! breaks intact. Exit: HTML the site drops into the page with `{@html}`.
//!
//! # Why this exists
//!
//! The renderer this replaces converted backticks and escaped everything
//! else, and left the line breaks to the consumer's CSS. Both halves of that
//! failed: `**bold**`, `- ` bullets and `[text](url)` reached the browser as
//! literal characters, and the one element that mattered — the method
//! summary — is rendered without `white-space: pre-line`, so every newline
//! collapsed into a space and a carefully written paragraph arrived as one
//! run-on line.
//!
//! Converting the markup and the breaks **here** settles both, and settles
//! them where one file decides it: a line break that is a `<br>` needs no
//! stylesheet to be a line break, and a component that renders it cannot get
//! it wrong.
//!
//! # Everything it emits is inline, and that is forced
//!
//! The same string is rendered in three places, and every one of them has
//! already opened an element around it: the module / class / trait blurb goes
//! into a `<p>`, the method detail into a `<p>`, the method summary into a
//! `<span>`. A `<p>`, a `<ul>` or a `<pre>` is invalid inside all three, and
//! a browser does not leave an invalid child where it was written — it closes
//! the open element and hoists the child out, taking the page's layout with
//! it.
//!
//! So the vocabulary here is `<br>`, `<strong>`, `<em>`, `<code>` and `<a>`,
//! and nothing else. A paragraph break is two `<br>`, a bullet is a `<br>`
//! and a `•`. That is less semantic than real block markup and it is the only
//! shape that is correct in all three consumers — two of which live in an
//! external package (`@axle-lang/ui`) this repository cannot edit.
//!
//! The day those components wrap the field in a `<div>`, this file gains real
//! blocks in one place and the site keeps working while it lands.

/// Render a doc-comment body to HTML.
pub(super) fn doc_html(src: &str) -> String {
    let blocks = parse_blocks(src);
    let mut out = String::new();
    for block in &blocks {
        if !out.is_empty() {
            // A blank line between blocks reads as a paragraph break, and two
            // `<br>` is the inline spelling of one.
            out.push_str("<br><br>");
        }
        match block {
            Block::Paragraph(lines) => out.push_str(&join_with_breaks(lines)),
            Block::List(items) => {
                let rendered: Vec<String> = items
                    .iter()
                    .map(|item| format!("• {}", join_with_breaks(item)))
                    .collect();
                out.push_str(&rendered.join("<br>"));
            }
            Block::Code(lines) => {
                let rendered: Vec<String> = lines
                    .iter()
                    .map(|l| format!("<code>{}</code>", html_escape(l)))
                    .collect();
                out.push_str(&rendered.join("<br>"));
            }
        }
    }
    out
}

/// Minimal HTML escape for the four characters that break a element or an
/// attribute. Not the full HTML5 entity set — this is text going into a
/// document we generate, not arbitrary input.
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

/// One block of a doc comment. Blocks are separated by a blank line, and a
/// list or a fence also ends the paragraph before it.
enum Block {
    Paragraph(Vec<String>),
    /// One entry per `-` / `*` item; an item is its own lines, so a
    /// continuation line indented under a bullet stays with it.
    List(Vec<Vec<String>>),
    Code(Vec<String>),
}

/// The lines of a paragraph or a list item, rendered inline and joined by
/// `<br>`.
///
/// A single newline is a line break and not a paragraph break, which is what
/// a doc comment means by it: the author wrapped a sentence to fit the
/// column, and losing that wrap is what made the summaries unreadable.
fn join_with_breaks(lines: &[String]) -> String {
    lines
        .iter()
        .map(|l| inline(l))
        .collect::<Vec<_>>()
        .join("<br>")
}

/// Split the source into blocks. Line-level structure only — the inline
/// spans are the next pass, so a `*` opening a list and a `*` opening an
/// emphasis are never asked to be the same question.
fn parse_blocks(src: &str) -> Vec<Block> {
    let mut blocks: Vec<Block> = Vec::new();
    let mut para: Vec<String> = Vec::new();
    let mut lines = src.lines().peekable();

    while let Some(raw) = lines.next() {
        let trimmed = raw.trim_start();

        if trimmed.starts_with("```") {
            flush_paragraph(&mut para, &mut blocks);
            let mut body = Vec::new();
            for line in lines.by_ref() {
                if line.trim_start().starts_with("```") {
                    break;
                }
                body.push(line.to_string());
            }
            blocks.push(Block::Code(body));
            continue;
        }

        if raw.trim().is_empty() {
            flush_paragraph(&mut para, &mut blocks);
            continue;
        }

        if let Some(first) = bullet_body(trimmed) {
            flush_paragraph(&mut para, &mut blocks);
            let mut items: Vec<Vec<String>> = vec![vec![first.to_string()]];
            while let Some(next) = lines.peek() {
                let next_trimmed = next.trim_start();
                if let Some(body) = bullet_body(next_trimmed) {
                    items.push(vec![body.to_string()]);
                } else if next.trim().is_empty() || bullet_indent(next) == 0 {
                    // A blank line or a line back at the left margin ends the
                    // list. The blank is consumed here rather than left for
                    // the loop, which would open an empty paragraph.
                    if next.trim().is_empty() {
                        lines.next();
                    }
                    break;
                } else if let Some(item) = items.last_mut() {
                    // Indented under the previous bullet: its continuation.
                    item.push(next_trimmed.to_string());
                }
                lines.next();
            }
            blocks.push(Block::List(items));
            continue;
        }

        // A `#` heading has no inline spelling and a doc comment's headings
        // are section labels rather than document structure, so it becomes a
        // bold line — valid wherever the text it leads is valid.
        let heading = trimmed.trim_start_matches('#');
        if heading.len() != trimmed.len() && heading.starts_with(' ') {
            para.push(format!("**{}**", heading.trim()));
            continue;
        }

        para.push(raw.trim_end().to_string());
    }
    flush_paragraph(&mut para, &mut blocks);
    blocks
}

/// The text after a `-` / `*` bullet marker, or `None` when the line is not
/// one. The space is required: `*emphasis*` at the start of a line is not a
/// list, and `-1` is not either.
fn bullet_body(trimmed: &str) -> Option<&str> {
    let rest = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))?;
    Some(rest.trim())
}

/// Leading-space count, for deciding whether a line continues the bullet
/// above it or starts something new at the margin.
fn bullet_indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

fn flush_paragraph(para: &mut Vec<String>, blocks: &mut Vec<Block>) {
    if !para.is_empty() {
        blocks.push(Block::Paragraph(std::mem::take(para)));
    }
}

/// Render one line's inline spans: code, bold, emphasis and links, with
/// everything else escaped.
///
/// Code is taken first and its content is never re-scanned, so `` `a * b` ``
/// stays multiplication rather than becoming an emphasis that swallows the
/// rest of the line.
fn inline(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut text = String::new();
    let mut i = 0;

    while i < chars.len() {
        // `code`
        if chars[i] == '`' {
            if let Some(end) = find_char(&chars, i + 1, '`') {
                push_escaped(&mut out, &mut text);
                out.push_str("<code>");
                out.push_str(&html_escape(&collect(&chars, i + 1, end)));
                out.push_str("</code>");
                i = end + 1;
                continue;
            }
        }
        // **bold**
        if chars[i] == '*' && chars.get(i + 1) == Some(&'*') {
            if let Some(end) = find_run(&chars, i + 2, '*', 2) {
                push_escaped(&mut out, &mut text);
                out.push_str("<strong>");
                out.push_str(&inline(&collect(&chars, i + 2, end)));
                out.push_str("</strong>");
                i = end + 2;
                continue;
            }
        }
        // *emphasis* / _emphasis_
        if chars[i] == '*' || chars[i] == '_' {
            let marker = chars[i];
            if chars.get(i + 1).is_some_and(|c| !c.is_whitespace()) {
                if let Some(end) = find_char(&chars, i + 1, marker) {
                    push_escaped(&mut out, &mut text);
                    out.push_str("<em>");
                    out.push_str(&inline(&collect(&chars, i + 1, end)));
                    out.push_str("</em>");
                    i = end + 1;
                    continue;
                }
            }
        }
        // [text](url)
        if chars[i] == '[' {
            if let Some(close) = find_char(&chars, i + 1, ']') {
                if chars.get(close + 1) == Some(&'(') {
                    if let Some(paren) = find_char(&chars, close + 2, ')') {
                        push_escaped(&mut out, &mut text);
                        let label = collect(&chars, i + 1, close);
                        let href = collect(&chars, close + 2, paren);
                        out.push_str("<a href=\"");
                        out.push_str(&html_escape(&href));
                        out.push_str("\">");
                        out.push_str(&inline(&label));
                        out.push_str("</a>");
                        i = paren + 1;
                        continue;
                    }
                }
            }
        }
        text.push(chars[i]);
        i += 1;
    }
    push_escaped(&mut out, &mut text);
    out
}

fn push_escaped(out: &mut String, text: &mut String) {
    if !text.is_empty() {
        out.push_str(&html_escape(text));
        text.clear();
    }
}

fn collect(chars: &[char], from: usize, to: usize) -> String {
    chars
        .get(from..to)
        .map(|s| s.iter().collect())
        .unwrap_or_default()
}

/// The next `needle` at or after `from`, or `None` — which leaves the marker
/// as ordinary text rather than opening a span that never closes.
fn find_char(chars: &[char], from: usize, needle: char) -> Option<usize> {
    (from..chars.len()).find(|&i| chars[i] == needle)
}

/// The next run of `count` consecutive `needle` at or after `from`.
fn find_run(chars: &[char], from: usize, needle: char, count: usize) -> Option<usize> {
    (from..chars.len().saturating_sub(count - 1))
        .find(|&i| (0..count).all(|k| chars.get(i + k) == Some(&needle)))
}

#[cfg(test)]
mod tests {
    use super::doc_html;

    #[test]
    fn test_doc_html_a_single_paragraph_is_plain_text() {
        assert_eq!(doc_html("Drop every element."), "Drop every element.");
    }

    /// Nothing this renders may open a block element.
    ///
    /// The three consumers have all opened a `<p>` or a `<span>` already, and
    /// a browser hoists an invalid child out of them rather than leaving it
    /// where it was written. Asserted over the whole vocabulary rather than
    /// per case, because the failure is silent: the page still renders, with
    /// the layout rearranged.
    #[test]
    fn test_doc_html_never_emits_a_block_element() {
        let sources = [
            "one\n\ntwo",
            "lead\n- a\n- b",
            "```\ncode\n```",
            "# Heading\nbody",
            "a\n\n- b\n\n```\nc\n```",
        ];
        for src in sources {
            let html = doc_html(src);
            for tag in ["<p>", "<ul>", "<li>", "<pre>", "<div>", "<h1", "<h4"] {
                assert!(
                    !html.contains(tag),
                    "`{tag}` is a block element and would be hoisted out of the \
                     `<p>` / `<span>` the site already opened — from {src:?} came {html:?}"
                );
            }
        }
    }

    #[test]
    fn test_doc_html_a_wrapped_sentence_keeps_its_break() {
        // The bug this file exists for: the author wrapped the line, and the
        // consumer rendered it without `white-space: pre-line`.
        assert_eq!(
            doc_html("Resets the length to zero but keeps the\nbacking buffer."),
            "Resets the length to zero but keeps the<br>backing buffer."
        );
    }

    #[test]
    fn test_doc_html_a_blank_line_is_a_paragraph_break() {
        assert_eq!(
            doc_html("Lead sentence.\n\nSecond thought."),
            "Lead sentence.<br><br>Second thought."
        );
    }

    #[test]
    fn test_doc_html_renders_the_inline_spans() {
        assert_eq!(doc_html("a `b` c"), "a <code>b</code> c");
        assert_eq!(doc_html("**O(1)** cost"), "<strong>O(1)</strong> cost");
        assert_eq!(doc_html("an *emphasis*"), "an <em>emphasis</em>");
        assert_eq!(
            doc_html("see [the page](https://x/y)"),
            "see <a href=\"https://x/y\">the page</a>"
        );
    }

    #[test]
    fn test_doc_html_escapes_around_the_spans() {
        assert_eq!(
            doc_html("`ArrayList<T>` & co"),
            "<code>ArrayList&lt;T&gt;</code> &amp; co"
        );
    }

    #[test]
    fn test_doc_html_does_not_read_markup_inside_code() {
        // `a * b` is multiplication; an emphasis opened here would swallow
        // the rest of the line.
        assert_eq!(
            doc_html("`a * b` and *c*"),
            "<code>a * b</code> and <em>c</em>"
        );
    }

    #[test]
    fn test_doc_html_an_unclosed_marker_stays_text() {
        assert_eq!(doc_html("2 * 3 = 6"), "2 * 3 = 6");
        assert_eq!(doc_html("a `b"), "a `b");
    }

    #[test]
    fn test_doc_html_renders_a_bullet_list() {
        assert_eq!(
            doc_html("Lead.\n\n- one\n- two"),
            "Lead.<br><br>• one<br>• two"
        );
    }

    #[test]
    fn test_doc_html_a_list_ends_the_paragraph_before_it() {
        // No blank line between the prose and the bullets — the list still
        // starts, rather than the bullets joining the paragraph.
        assert_eq!(
            doc_html("Lead.\n- one\n- two"),
            "Lead.<br><br>• one<br>• two"
        );
    }

    #[test]
    fn test_doc_html_a_fence_becomes_code_lines() {
        assert_eq!(
            doc_html("Lead.\n\n```\nlet x = 1;\nlet y = 2;\n```"),
            "Lead.<br><br><code>let x = 1;</code><br><code>let y = 2;</code>"
        );
    }

    #[test]
    fn test_doc_html_a_leading_fence_is_followed_by_its_prose() {
        assert_eq!(
            doc_html("```\nx\n```\nafter"),
            "<code>x</code><br><br>after"
        );
    }

    #[test]
    fn test_doc_html_a_heading_becomes_a_bold_line() {
        assert_eq!(doc_html("# Title\nbody"), "<strong>Title</strong><br>body");
    }

    #[test]
    fn test_doc_html_of_empty_input_is_empty() {
        assert_eq!(doc_html(""), "");
        assert_eq!(doc_html("\n\n"), "");
    }
}
