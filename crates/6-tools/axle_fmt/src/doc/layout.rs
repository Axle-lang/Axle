//! Width-aware renderer for the [`Doc`] algebra — the classic Wadler
//! "prettier printer" made iterative.
//!
//! Entry invariant: a pure [`Doc`] tree plus a fully-resolved
//! [`FmtConfig`]. Exit invariant: a `String` whose every line is ≤
//! `max_line_width` whenever the breaks needed to achieve that exist in
//! the tree, with no trailing whitespace and a single terminating
//! newline.
//!
//! Each [`Doc::Group`] is laid out flat when its flattened width (plus
//! the text that follows on the same line) fits the remaining columns,
//! and broken otherwise. The lookahead is [`fits`]: it scans the group
//! flat and then the continuation in its own mode, stopping at the first
//! break that ends the current line.

use std::collections::HashSet;

use crate::config::FmtConfig;
use crate::doc::Doc;

/// Whether a group is laid out on one line or across several.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Flat,
    Break,
}

/// One pending render command: the indentation column it carries, the
/// mode it inherits, and the document to emit.
type Cmd<'a> = (usize, Mode, &'a Doc);

/// Render `doc` to a string under `cfg`.
pub fn layout(doc: &Doc, cfg: &FmtConfig) -> String {
    let width = cfg.max_line_width as i64;
    let iw = cfg.indent_width.max(1);
    let mut out = String::new();
    let mut col: i64 = 0;
    let mut line: usize = 0;
    let mut keeps_trailing: HashSet<usize> = HashSet::new();
    let mut stack: Vec<Cmd> = vec![(0, Mode::Break, doc)];

    while let Some((ind, mode, d)) = stack.pop() {
        match d {
            Doc::Nil => {}
            Doc::Text(s) => {
                out.push_str(s);
                col += s.chars().count() as i64;
            }
            Doc::Verbatim(s) => {
                out.push_str(s);
                col += s.chars().count() as i64;
                keeps_trailing.insert(line);
            }
            Doc::Concat(parts) => {
                for p in parts.iter().rev() {
                    stack.push((ind, mode, p));
                }
            }
            Doc::Indent(inner) => stack.push((ind + iw, mode, inner)),
            Doc::Group(inner) => {
                let flat_fits = fits(width - col, ind, inner, &stack, iw);
                let m = if flat_fits { Mode::Flat } else { Mode::Break };
                stack.push((ind, m, inner));
            }
            Doc::Line => match mode {
                Mode::Flat => {
                    out.push(' ');
                    col += 1;
                }
                Mode::Break => {
                    col = break_line(&mut out, ind, cfg);
                    line += 1;
                }
            },
            Doc::SoftLine => match mode {
                Mode::Flat => {}
                Mode::Break => {
                    col = break_line(&mut out, ind, cfg);
                    line += 1;
                }
            },
            Doc::HardLine => {
                col = break_line(&mut out, ind, cfg);
                line += 1;
            }
            Doc::IfBreak(broken, flat) => match mode {
                Mode::Flat => stack.push((ind, mode, flat)),
                Mode::Break => stack.push((ind, mode, broken)),
            },
        }
    }

    finish(out, &keeps_trailing)
}

/// Emit a newline followed by `ind` columns of indentation; return the
/// new column.
fn break_line(out: &mut String, ind: usize, cfg: &FmtConfig) -> i64 {
    out.push('\n');
    if cfg.use_tabs {
        for _ in 0..(ind / cfg.indent_width.max(1)) {
            out.push('\t');
        }
    } else {
        for _ in 0..ind {
            out.push(' ');
        }
    }
    ind as i64
}

/// Decide whether the group `group` (laid out flat) plus the
/// continuation `rest` fits within `width` remaining columns.
///
/// The group's own contents are scanned in [`Mode::Flat`]; the
/// continuation keeps each command's own mode. The scan ends — and the
/// line is deemed to fit — at the first break taken in [`Mode::Break`]
/// (it ends the current line), or fails the instant the budget goes
/// negative or a forced [`Doc::HardLine`] is hit while flat.
fn fits(width: i64, ind: usize, group: &Doc, rest: &[Cmd], iw: usize) -> bool {
    if width < 0 {
        return false;
    }
    let mut remaining = width;
    let mut local: Vec<Cmd> = vec![(ind, Mode::Flat, group)];
    let mut rest_idx = rest.len();

    loop {
        let (i, mode, d) = match local.pop() {
            Some(cmd) => cmd,
            None => {
                if rest_idx == 0 {
                    return true;
                }
                rest_idx -= 1;
                rest[rest_idx]
            }
        };
        match d {
            Doc::Nil => {}
            Doc::Text(s) | Doc::Verbatim(s) => {
                remaining -= s.chars().count() as i64;
                if remaining < 0 {
                    return false;
                }
            }
            Doc::Concat(parts) => {
                for p in parts.iter().rev() {
                    local.push((i, mode, p));
                }
            }
            Doc::Indent(inner) => local.push((i + iw, mode, inner)),
            // A nested group inherits the mode it was met in: inside the
            // group under test that is Flat (the hypothetical being tested),
            // in the continuation it is Break — a breakable group there is
            // measured as the break it will take, not as its whole flat
            // width. Probing it flat instead makes the outer group's
            // decision read through a list that will break anyway, and the
            // same statement then lays out differently depending on whether
            // the list was broken by width or by the author — the output
            // stops being a fixed point.
            Doc::Group(inner) => local.push((i, mode, inner)),
            Doc::Line => match mode {
                Mode::Flat => {
                    remaining -= 1;
                    if remaining < 0 {
                        return false;
                    }
                }
                Mode::Break => return true,
            },
            Doc::SoftLine => match mode {
                Mode::Flat => {}
                Mode::Break => return true,
            },
            Doc::HardLine => match mode {
                Mode::Flat => return false,
                Mode::Break => return true,
            },
            Doc::IfBreak(broken, flat) => match mode {
                Mode::Flat => local.push((i, mode, flat)),
                Mode::Break => local.push((i, mode, broken)),
            },
        }
    }
}

/// Final clean-up: trim trailing whitespace from every line but the ones that
/// carry verbatim source, and ensure the output ends with exactly one newline.
fn finish(rendered: String, keeps_trailing: &HashSet<usize>) -> String {
    let mut out = String::with_capacity(rendered.len() + 1);
    for (i, line) in rendered.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        if keeps_trailing.contains(&i) {
            out.push_str(line);
        } else {
            out.push_str(line.trim_end());
        }
    }
    let trimmed = out.trim_end_matches('\n');
    let mut result = trimmed.to_string();
    if !result.is_empty() {
        result.push('\n');
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::{concat, group, indent, text, Doc};

    fn cfg(width: usize) -> FmtConfig {
        FmtConfig {
            max_line_width: width,
            ..Default::default()
        }
    }

    #[test]
    fn test_layout_group_stays_flat_when_it_fits() {
        let d = group(concat(vec![text("a"), Doc::Line, text("b")]));
        assert_eq!(layout(&d, &cfg(80)), "a b\n");
    }

    #[test]
    fn test_layout_group_breaks_when_too_wide() {
        let d = group(concat(vec![
            text("aaaa"),
            indent(concat(vec![Doc::Line, text("bbbb")])),
        ]));
        assert_eq!(layout(&d, &cfg(5)), "aaaa\n    bbbb\n");
    }

    #[test]
    fn test_layout_hardline_always_breaks() {
        let d = concat(vec![text("a"), Doc::HardLine, text("b")]);
        assert_eq!(layout(&d, &cfg(80)), "a\nb\n");
    }

    #[test]
    fn test_finish_strips_trailing_whitespace() {
        let d = concat(vec![text("a   "), Doc::HardLine, text("b")]);
        assert_eq!(layout(&d, &cfg(80)), "a\nb\n");
    }
}
