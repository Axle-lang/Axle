//! The blocks still out when a measured process leaves, grouped by size.
//!
//! Entry: the tracker's live addresses and the counted string buffers. Exit: a
//! total line and at most [`LIVE_GROUPS_SHOWN`] group lines, largest holding
//! first, the rest summed into one; nothing at all when no block is out.
//!
//! The maps are read under their locks and printed after they are released, and
//! nothing here allocates through a counting shim: its own storage is the
//! staticlib's, which the redirect does not reach.

use core::fmt::Arguments;
use std::collections::HashMap;

use axle_common::abi::alloc_report::{self, LINE_PREFIX};

use crate::alloc_track::{for_each_counted_string, for_each_live_block};
use crate::diag;
use crate::hash::FxBuildHasher;

/// How many groups the listing spells out.
const LIVE_GROUPS_SHOWN: usize = 16;

/// Which door handed a live block out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum BlockKind {
    /// A `malloc`-family or huge-tier block.
    Block,
    /// A string buffer from the recycler.
    String,
}

impl BlockKind {
    /// The word the report spells it with.
    fn name(self) -> &'static str {
        match self {
            BlockKind::Block => alloc_report::KIND_BLOCK,
            BlockKind::String => alloc_report::KIND_STRING,
        }
    }
}

/// The live blocks that share a kind and a size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LiveGroup {
    kind: BlockKind,
    size: u64,
    count: u64,
}

impl LiveGroup {
    /// The bytes the group holds.
    fn bytes(&self) -> u64 {
        self.size.saturating_mul(self.count)
    }
}

/// Every group of live blocks, the largest holding first.
struct LiveBlocks {
    groups: Vec<LiveGroup>,
}

impl LiveBlocks {
    /// What the tracker holds as the process leaves.
    fn read() -> Self {
        let mut counts: HashMap<(BlockKind, u64), u64, FxBuildHasher> =
            HashMap::with_hasher(FxBuildHasher::new());
        for_each_live_block(|size| *counts.entry((BlockKind::Block, size)).or_insert(0) += 1);
        for_each_counted_string(|size| *counts.entry((BlockKind::String, size)).or_insert(0) += 1);
        Self::from_counts(counts.into_iter())
    }

    /// Order `counts` by bytes held, then size, then kind, so two runs of one
    /// program list their blocks alike whatever order the maps answered in.
    fn from_counts(counts: impl Iterator<Item = ((BlockKind, u64), u64)>) -> Self {
        let mut groups: Vec<LiveGroup> = counts
            .map(|((kind, size), count)| LiveGroup { kind, size, count })
            .collect();
        groups
            .sort_unstable_by(|a, b| (b.bytes(), b.size, a.kind).cmp(&(a.bytes(), a.size, b.kind)));
        Self { groups }
    }

    /// Hand each line of the listing to `emit`.
    fn write_lines(&self, mut emit: impl FnMut(Arguments<'_>)) {
        if self.groups.is_empty() {
            return;
        }
        let (blocks, bytes) = Self::sum(&self.groups);
        emit(format_args!(
            "{LINE_PREFIX}{}={blocks} {}={bytes}",
            alloc_report::LIVE_BLOCKS,
            alloc_report::LIVE_BYTES,
        ));
        let shown = self.groups.len().min(LIVE_GROUPS_SHOWN);
        let (listed, rest) = self.groups.split_at(shown);
        for group in listed {
            emit(format_args!(
                "{LINE_PREFIX}{} {}={} {}={} {}={}",
                alloc_report::LIVE,
                alloc_report::LIVE_SIZE,
                group.size,
                alloc_report::LIVE_COUNT,
                group.count,
                alloc_report::LIVE_KIND,
                group.kind.name(),
            ));
        }
        if rest.is_empty() {
            return;
        }
        let (blocks, bytes) = Self::sum(rest);
        emit(format_args!(
            "{LINE_PREFIX}{} {}={} {}={blocks} {}={bytes}",
            alloc_report::LIVE_OTHER,
            alloc_report::LIVE_GROUPS,
            rest.len(),
            alloc_report::LIVE_BLOCKS,
            alloc_report::LIVE_BYTES,
        ));
    }

    /// Blocks and bytes across `groups`.
    fn sum(groups: &[LiveGroup]) -> (u64, u64) {
        groups.iter().fold((0, 0), |(blocks, bytes), group| {
            (blocks + group.count, bytes.saturating_add(group.bytes()))
        })
    }
}

/// Write the listing to stderr.
pub(super) fn report() {
    LiveBlocks::read().write_lines(diag::diag_eprint);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The listing of `counts`, one string per line.
    fn lines(counts: &[((BlockKind, u64), u64)]) -> Vec<String> {
        let mut written = Vec::new();
        LiveBlocks::from_counts(counts.iter().copied())
            .write_lines(|line| written.push(line.to_string()));
        written
    }

    /// A clean program lists nothing, not even a zero total.
    #[test]
    fn test_live_blocks_none_out_writes_nothing() {
        assert!(lines(&[]).is_empty());
    }

    /// The total comes first, then the groups by bytes held: many small blocks
    /// outrank one larger one they outweigh.
    #[test]
    fn test_live_blocks_lists_the_largest_holding_first() {
        let written = lines(&[
            ((BlockKind::Block, 100), 1),
            ((BlockKind::String, 16), 10),
            ((BlockKind::Block, 0), 2),
        ]);
        assert_eq!(
            written,
            [
                "axle-alloc-stats: live_blocks=13 live_bytes=260",
                "axle-alloc-stats: live size=16 count=10 kind=string",
                "axle-alloc-stats: live size=100 count=1 kind=block",
                "axle-alloc-stats: live size=0 count=2 kind=block",
            ]
        );
    }

    /// Past the limit the remaining groups are one line, and the total still
    /// covers them.
    #[test]
    fn test_live_blocks_sums_the_groups_past_the_limit() {
        let counts: Vec<((BlockKind, u64), u64)> = (1..=LIVE_GROUPS_SHOWN as u64 + 2)
            .map(|size| ((BlockKind::Block, size), 1))
            .collect();
        let written = lines(&counts);
        assert_eq!(written.len(), LIVE_GROUPS_SHOWN + 2);
        assert_eq!(
            written[0],
            "axle-alloc-stats: live_blocks=18 live_bytes=171"
        );
        assert_eq!(
            written[LIVE_GROUPS_SHOWN + 1],
            "axle-alloc-stats: live_other groups=2 live_blocks=2 live_bytes=3"
        );
    }

    /// The same size from two doors stays two groups.
    #[test]
    fn test_live_blocks_keeps_kinds_apart() {
        let written = lines(&[((BlockKind::String, 8), 1), ((BlockKind::Block, 8), 1)]);
        assert_eq!(
            written[1],
            "axle-alloc-stats: live size=8 count=1 kind=block"
        );
        assert_eq!(
            written[2],
            "axle-alloc-stats: live size=8 count=1 kind=string"
        );
    }
}
