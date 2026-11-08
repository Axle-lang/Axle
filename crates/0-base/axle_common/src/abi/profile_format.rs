//! The profile dump's wire format: one place that writes a line and one that
//! reads it.
//!
//! The runtime writes the dump at exit and `axle_cli` reads it. Both ends go
//! through [`write_node`] and [`read_node`], because a column moved on one side
//! alone is a byte count read as a time with nothing going red; the round-trip
//! test below holds the pair.
//!
//! ```text
//! # axle-profile 1
//! node 12;7;3 1200 5000000 4096 0 2048
//! #    path    calls self_ns alloc live peak
//! ```
//!
//! The digits are written by hand, without `format!`: the runtime links this
//! module, and naming the formatting machinery pulls it into every binary that
//! does.

/// First line of a profile dump: the format name and its version.
pub const HEADER: &str = "# axle-profile 1";

/// The word that opens a call-path line.
pub const NODE_KEYWORD: &str = "node";

/// Between the function ids of a call path, outermost first.
pub const PATH_SEPARATOR: char = ';';

/// What one call path cost, in the order its columns are written.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NodeCounters {
    /// Times the path was entered.
    pub calls: u64,
    /// Nanoseconds spent in the frame itself.
    pub self_ns: u64,
    /// Bytes the path ever asked for.
    pub alloc_bytes: u64,
    /// Bytes the path still held when the dump was written.
    pub live_bytes: u64,
    /// The most bytes the path held at once.
    pub peak_live: u64,
}

impl NodeCounters {
    /// How many columns follow the path on a line.
    const COLUMNS: usize = 5;

    fn columns(self) -> [u64; Self::COLUMNS] {
        [
            self.calls,
            self.self_ns,
            self.alloc_bytes,
            self.live_bytes,
            self.peak_live,
        ]
    }
}

/// Append the line for the call path `path` (ids joined by [`PATH_SEPARATOR`]).
pub fn write_node(out: &mut String, path: &str, counters: NodeCounters) {
    out.push_str(NODE_KEYWORD);
    out.push(' ');
    out.push_str(path);
    for column in counters.columns() {
        out.push(' ');
        push_decimal(out, column);
    }
    out.push('\n');
}

/// The path text and counters of one dump line, or `None` for a line that is not
/// a call path or is one short of a column.
///
/// A short row is a truncated write, and guessing which column is missing would
/// put a byte count in a time column.
pub fn read_node(line: &str) -> Option<(&str, NodeCounters)> {
    let mut parts = line.split(' ');
    if parts.next()? != NODE_KEYWORD {
        return None;
    }
    let path = parts.next()?;
    // Exactly the five columns, each a number: a column that does not parse
    // cannot be skipped, since every later one would then be read one place early.
    let mut numbers = [0u64; NodeCounters::COLUMNS];
    for slot in &mut numbers {
        *slot = parts.next()?.parse().ok()?;
    }
    if parts.next().is_some() {
        return None;
    }
    let [calls, self_ns, alloc_bytes, live_bytes, peak_live] = numbers;
    Some((
        path,
        NodeCounters {
            calls,
            self_ns,
            alloc_bytes,
            live_bytes,
            peak_live,
        },
    ))
}

/// Append a decimal integer without `format!`.
pub fn push_decimal(out: &mut String, mut value: u64) {
    /// Digits in `u64::MAX`.
    const MAX_DIGITS: usize = 20;
    if value == 0 {
        out.push('0');
        return;
    }
    let mut digits = [0u8; MAX_DIGITS];
    let mut len = 0;
    while value > 0 {
        digits[len] = b'0' + (value % 10) as u8;
        value /= 10;
        len += 1;
    }
    for digit in digits[..len].iter().rev() {
        out.push(*digit as char);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COUNTERS: NodeCounters = NodeCounters {
        calls: 1200,
        self_ns: 5_000_000,
        alloc_bytes: 4096,
        live_bytes: 0,
        peak_live: 2048,
    };

    #[test]
    fn test_write_node_then_read_node_returns_the_same_columns() {
        let mut out = String::new();
        write_node(&mut out, "12;7;3", COUNTERS);
        assert_eq!(read_node(out.trim_end()), Some(("12;7;3", COUNTERS)));
    }

    #[test]
    fn test_write_node_orders_the_columns_as_the_header_documents() {
        let mut out = String::new();
        write_node(&mut out, "9", COUNTERS);
        assert_eq!(out, "node 9 1200 5000000 4096 0 2048\n");
    }

    #[test]
    fn test_read_node_refuses_a_short_row_and_a_foreign_line() {
        assert_eq!(read_node("node 9 1 2 3 4"), None);
        assert_eq!(
            read_node("node 9 1 x 2 3 4 5"),
            None,
            "an unreadable column"
        );
        assert_eq!(read_node("node 9 1 2 3 4 5 6"), None, "a sixth column");
        assert_eq!(read_node("# axle-profile 1"), None);
        assert_eq!(read_node("path 9 1 2 3 4 5"), None);
    }

    #[test]
    fn test_push_decimal_writes_the_decimal() {
        let mut s = String::new();
        push_decimal(&mut s, 0);
        push_decimal(&mut s, 1);
        push_decimal(&mut s, u64::MAX);
        assert_eq!(s, format!("01{}", u64::MAX));
    }
}
