//! Line diff — what a reformat changed, per line.
//!
//! One responsibility: turn two texts into a per-line edit script. The
//! formatter's callers (the CLI's `--diff`, the MCP's `axle_fmt` tool)
//! both answer "what would change?" from it, so it lives here beside the
//! output it describes and the two drivers cannot drift apart. The
//! algorithm is a longest-common-subsequence walk over the lines, with the
//! common prefix and suffix trimmed first so the table only covers what
//! actually moved; past the cell budget the script degrades to "remove the
//! middle, add the middle", which is still a correct (if coarser) answer.
//!
//! Entry: the text as it is and as the formatter would write it. Exit:
//! one [`DiffLine`] per output line, in order, with no trailing newline of
//! its own — the caller owns the presentation.

/// Largest table the LCS may build, in cells (`before × after` lines of
/// the trimmed middle). A diff past it falls back to the coarse
/// whole-middle script rather than allocating without bound.
const MAX_LCS_CELLS: usize = 4_000_000;

/// What one output line is, relative to the text before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLineKind {
    /// Present in both texts.
    Keep,
    /// Added by the reformat.
    Added,
    /// Removed by the reformat.
    Removed,
}

/// One line of the edit script.
#[derive(Debug)]
pub struct DiffLine {
    /// What happened to this line.
    pub kind: DiffLineKind,
    /// The line's text, without its newline.
    pub text: String,
}

/// A line as the script reports it: without its terminating newline, which the
/// comparison already saw.
fn shown(line: &str) -> String {
    let without_newline = line.strip_suffix('\n').unwrap_or(line);
    without_newline
        .strip_suffix('\r')
        .unwrap_or(without_newline)
        .to_string()
}

/// The per-line edit script from `before` to `after`, in output order.
///
/// Lines are compared with their terminators, so a file that only changes its
/// line endings or gains its final newline is a change, not an all-`Keep`
/// script.
pub fn line_diff(before: &str, after: &str) -> Vec<DiffLine> {
    let a: Vec<&str> = before.split_inclusive('\n').collect();
    let b: Vec<&str> = after.split_inclusive('\n').collect();

    // Trim what both texts agree on: the LCS table then covers only the
    // middle that actually moved.
    let mut start = 0;
    while start < a.len() && start < b.len() && a[start] == b[start] {
        start += 1;
    }
    let (mut end_a, mut end_b) = (a.len(), b.len());
    while end_a > start && end_b > start && a[end_a - 1] == b[end_b - 1] {
        end_a -= 1;
        end_b -= 1;
    }

    let mut out: Vec<DiffLine> = a[..start]
        .iter()
        .map(|l| DiffLine {
            kind: DiffLineKind::Keep,
            text: shown(l),
        })
        .collect();
    out.extend(middle_diff(&a[start..end_a], &b[start..end_b]));
    out.extend(a[end_a..].iter().map(|l| DiffLine {
        kind: DiffLineKind::Keep,
        text: shown(l),
    }));
    out
}

/// The edit script for the trimmed middle: an LCS walk when it fits the
/// cell budget, otherwise the coarse script.
fn middle_diff(a: &[&str], b: &[&str]) -> Vec<DiffLine> {
    if a.len().saturating_mul(b.len()) > MAX_LCS_CELLS {
        let mut out: Vec<DiffLine> = a
            .iter()
            .map(|l| DiffLine {
                kind: DiffLineKind::Removed,
                text: shown(l),
            })
            .collect();
        out.extend(b.iter().map(|l| DiffLine {
            kind: DiffLineKind::Added,
            text: shown(l),
        }));
        return out;
    }
    let (n, m) = (a.len(), b.len());
    // dp[i][j] = LCS length of a[i..] and b[j..].
    let mut dp = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if a[i] == b[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }
    let mut out = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < n && j < m {
        if a[i] == b[j] {
            out.push(DiffLine {
                kind: DiffLineKind::Keep,
                text: shown(a[i]),
            });
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            out.push(DiffLine {
                kind: DiffLineKind::Removed,
                text: shown(a[i]),
            });
            i += 1;
        } else {
            out.push(DiffLine {
                kind: DiffLineKind::Added,
                text: shown(b[j]),
            });
            j += 1;
        }
    }
    out.extend(a[i..].iter().map(|l| DiffLine {
        kind: DiffLineKind::Removed,
        text: shown(l),
    }));
    out.extend(b[j..].iter().map(|l| DiffLine {
        kind: DiffLineKind::Added,
        text: shown(l),
    }));
    out
}

/// Render an edit script as plain text, one prefixed line per entry — a
/// space for a kept line, `-` for a removed one, `+` for an added one. The
/// `--json` report and the MCP tool present a script this way, so the two
/// cannot spell the same change differently.
pub fn render_plain(lines: &[DiffLine]) -> String {
    let mut out = String::new();
    for l in lines {
        let sign = match l.kind {
            DiffLineKind::Keep => " ",
            DiffLineKind::Added => "+",
            DiffLineKind::Removed => "-",
        };
        out.push_str(sign);
        out.push_str(&l.text);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(out: &[DiffLine]) -> Vec<DiffLineKind> {
        out.iter().map(|l| l.kind).collect()
    }

    #[test]
    fn test_line_diff_a_line_ending_change_is_not_all_keeps() {
        let out = line_diff("a\r\n", "a\n");
        assert!(kinds(&out).iter().any(|k| *k != DiffLineKind::Keep));
        let out = line_diff("a", "a\n");
        assert!(kinds(&out).iter().any(|k| *k != DiffLineKind::Keep));
    }

    #[test]
    fn test_line_diff_shows_a_crlf_line_without_its_carriage_return() {
        let out = line_diff("a\r\n", "b\r\n");
        assert_eq!(out[0].text, "a");
        assert_eq!(out[1].text, "b");
    }

    #[test]
    fn test_line_diff_identical_text_is_all_keeps() {
        let out = line_diff("a\nb\n", "a\nb\n");
        assert_eq!(kinds(&out), vec![DiffLineKind::Keep; 2]);
    }

    #[test]
    fn test_line_diff_marks_the_changed_line_once() {
        let out = line_diff("let x = 1;\nlet y = 2;\n", "let x = 1;\nlet y  = 2;\n");
        assert_eq!(
            kinds(&out),
            vec![
                DiffLineKind::Keep,
                DiffLineKind::Removed,
                DiffLineKind::Added
            ]
        );
        assert_eq!(out[2].text, "let y  = 2;");
    }

    #[test]
    fn test_line_diff_empty_after_removes_everything() {
        let out = line_diff("a\nb\n", "");
        assert_eq!(kinds(&out), vec![DiffLineKind::Removed; 2]);
    }

    #[test]
    fn test_render_plain_prefixes_each_line_with_its_kind() {
        let out = render_plain(&line_diff("a\nb\n", "a\nc\n"));
        assert_eq!(out, " a\n-b\n+c\n");
    }
}
