//! Formatting directives lifted out of the comments.
//!
//! Entry: the recovered comments of a source. Exit: the byte ranges the
//! lowering must re-emit untouched. The markers themselves re-emit as the
//! ordinary comments they are.

use super::comment::Comment;
use crate::files::source::line_start;

/// A line comment whose whole text opens a directive region. A directive
/// must own its line: a marker glued behind code is left alone (it reads
/// as prose, not as an instruction), and an unknown `// fmt: …` spelling
/// is prose too.
const FMT_OFF_MARKER: &str = "// fmt: off";
/// Closes an open [`FMT_OFF_MARKER`] region.
const FMT_ON_MARKER: &str = "// fmt: on";
/// Skips the one construct written on the next line.
const FMT_IGNORE_MARKER: &str = "// fmt-ignore";

/// A byte range the lowering must re-emit untouched: opened by a
/// [`FMT_OFF_MARKER`] line (through the matching [`FMT_ON_MARKER`], or the
/// end of source), or by a [`FMT_IGNORE_MARKER`] (through the end of the
/// following line, so the construct written there is skipped alone).
#[derive(Debug, Clone, Copy)]
pub struct FmtOffRegion {
    /// First byte of the marker's own line.
    pub start: u32,
    /// First byte past the region (exclusive).
    pub end: u32,
}

impl FmtOffRegion {
    /// Lift the formatting directives out of the comments: `off` regions run
    /// from their marker's line to the `on` marker's line (or the end of
    /// source), an `ignore` region covers its own line plus the following one
    /// — enough that the construct written there starts inside it.
    pub(super) fn lift(source: &str, comments: &[Comment]) -> Vec<FmtOffRegion> {
        let len = u32::try_from(source.len()).unwrap_or(u32::MAX);
        let mut out = Vec::new();
        let mut open: Option<u32> = None;
        for c in comments {
            if c.block {
                continue;
            }
            let Some(line) = c.lines.first().map(String::as_str) else {
                continue;
            };
            // A comment starts on a character boundary, so the line is always
            // found; one that is not is no directive.
            let Some(marker_line) = line_start(source, c.start) else {
                continue;
            };
            let before = source
                .get(marker_line as usize..c.start as usize)
                .unwrap_or("");
            // A directive owns its line: one glued behind code reads as prose.
            if !before.trim().is_empty() {
                continue;
            }
            match line {
                FMT_OFF_MARKER => {
                    if open.is_none() {
                        open = Some(marker_line);
                    }
                }
                FMT_ON_MARKER => {
                    if let Some(start) = open.take() {
                        out.push(FmtOffRegion {
                            start,
                            end: marker_line,
                        });
                    }
                }
                FMT_IGNORE_MARKER => out.push(FmtOffRegion {
                    start: marker_line,
                    end: end_of_line_below(source, c.start, len),
                }),
                _ => {}
            }
        }
        if let Some(start) = open {
            out.push(FmtOffRegion { start, end: len });
        }
        out
    }
}

/// The end of the line below the one `pos` is on — the end of the region a
/// `// fmt-ignore` marker covers. The end of source when there is none.
fn end_of_line_below(source: &str, pos: u32, len: u32) -> u32 {
    let after = pos as usize;
    let next_line = match source.get(after..).and_then(|s| s.find('\n')) {
        Some(i) => after + i + 1,
        None => return len,
    };
    match source.get(next_line..).and_then(|s| s.find('\n')) {
        Some(i) => u32::try_from(next_line + i).unwrap_or(len),
        None => len,
    }
}
