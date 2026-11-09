//! Run alignment — the shared column a run of sibling lines pads to.
//!
//! Two features rest on the same rule: a block of field declarations lines
//! their `:` up, and a run of trailing comments starts at a shared column.
//! Both pad a run of adjacent lines to the run's widest entry, and both
//! refuse to when the padding would be abusive — a lone line has nothing to
//! align with, and a run whose widths are too ragged would push the short
//! entries dozens of columns past their own content.
//!
//! Entry: the widths of the entries in one run (contiguous, unbroken by a
//! blank line or a non-participating sibling). Exit: the shared column, or
//! `None` when each entry falls back to its natural width.

/// Largest width spread (longest minus shortest entry) within a run for
/// which columns are still aligned. Beyond it the padding on the short
/// entries would be "abusive", so each falls back to its natural width.
/// Keeps `x = 1; // a` next to `longCall(a, b); // b` from pushing the
/// first comment 20 columns right.
pub(crate) const MAX_SPREAD: usize = 24;

/// The shared column for one run of entry widths, when one is reasonable:
/// at least two entries (a lone line has nothing to align with) whose
/// spread stays within [`MAX_SPREAD`]. `None` means every entry pads to
/// its own width.
pub(crate) fn run_column(widths: &[usize]) -> Option<usize> {
    if widths.len() < 2 {
        return None;
    }
    let max = widths.iter().copied().max()?;
    let min = widths.iter().copied().min()?;
    (max - min <= MAX_SPREAD).then_some(max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_run_column_aligns_a_tight_run() {
        assert_eq!(run_column(&[4, 9, 6]), Some(9));
    }

    #[test]
    fn test_run_column_refuses_lone_and_ragged_runs() {
        assert_eq!(run_column(&[7]), None);
        assert_eq!(run_column(&[1, 1 + MAX_SPREAD + 1]), None);
    }
}
