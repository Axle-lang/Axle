//! What sits directly above a construct: the comment and annotation block that
//! belongs to it.

use crate::files::source::line_start;

/// First byte of the block of comment and annotation lines sitting directly
/// above `pos`, with no blank line between them and the construct.
///
/// A blank line *above* a member's doc comment is what separates that member
/// from the one before it, and a scanner that starts at the declaration
/// keyword cannot see it: the doc text sits between the blank and the
/// keyword. The sequencer's blank-line count and the field-alignment run
/// both ask this function instead, so a documented member keeps the author's
/// separation.
pub(crate) fn leading_block_start(src: &str, pos: u32) -> u32 {
    let Some(mut start) = line_start(src, pos) else {
        return pos;
    };
    while start > 0 {
        let prev_end = start - 1;
        let Some(prev_start) = line_start(src, prev_end) else {
            break;
        };
        let line = src
            .get(prev_start as usize..prev_end as usize)
            .unwrap_or("");
        let text = line.trim();
        if text.is_empty() {
            break;
        }
        let leads = text.starts_with("//")
            || text.starts_with("/*")
            || text.starts_with("*/")
            || text.starts_with('*')
            || text.starts_with('@');
        if !leads {
            break;
        }
        start = prev_start;
    }
    start
}
