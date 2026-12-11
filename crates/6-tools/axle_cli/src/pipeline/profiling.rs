//! `--verbose` / `--timings` driver glue for the cross-crate
//! [`Profiler`](axle_common::Profiler).
//!
//! L4 owns the two things L1's profiler deliberately doesn't: the OS
//! RSS probe ([`current_rss_bytes`], injected so sema/codegen stay
//! OS-agnostic) and the stderr rendering ([`render`]). Sema and codegen
//! only record samples into the profiler this module builds.

use std::time::Duration;

use axle_common::{PassSample, Profiler};

use super::PipelineOptions;

/// Build a profiler matching the CLI verbosity. `--verbose` records
/// per-pass time **and** RSS; `--timings` records time only (no probe);
/// neither flag yields a disabled profiler that adds no overhead.
pub(crate) fn make_profiler(opts: &PipelineOptions) -> Profiler {
    if opts.verbose > 0 {
        Profiler::new(Some(current_rss_bytes))
    } else if opts.timings {
        Profiler::new(None)
    } else {
        Profiler::disabled()
    }
}

/// Current process resident set size (working set) in bytes, or `0`
/// when the platform probe is unavailable.
#[cfg(windows)]
fn current_rss_bytes() -> u64 {
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    let mut pmc: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    pmc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: `GetCurrentProcess` returns a pseudo-handle that needs no
    // close; `pmc` is a zeroed, correctly-`cb`-sized output buffer the
    // call fills. A zero return means failure, handled by reporting 0.
    let ok = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut pmc, pmc.cb) };
    if ok != 0 {
        pmc.WorkingSetSize as u64
    } else {
        0
    }
}

/// Linux: resident pages from `/proc/self/statm` × page size.
#[cfg(target_os = "linux")]
fn current_rss_bytes() -> u64 {
    let Ok(statm) = std::fs::read_to_string("/proc/self/statm") else {
        return 0;
    };
    // Fields: size resident shared … (in pages). Field 1 is resident.
    let resident_pages: u64 = statm
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    resident_pages * 4096
}

/// Other targets: no probe wired — the RSS columns render as `—`.
#[cfg(not(any(windows, target_os = "linux")))]
fn current_rss_bytes() -> u64 {
    0
}

/// The narrowest the (tree + label) column is drawn, in display chars, so a
/// short profile keeps the same shape from one build to the next.
const LABEL_COL_MIN: usize = 34;

/// Blank columns kept between the longest label and the time column.
const LABEL_GUTTER: usize = 2;

/// Width of one right-aligned value column (time, Δram, rss).
const VALUE_COL: usize = 10;

/// The column layout of one rendered profile.
///
/// The label column is sized from the rows it holds: a pass name longer than
/// a fixed width would push its own figures out of the columns every other
/// row lines up in.
struct Columns {
    /// Width of the (tree + label) column, in display chars.
    label: usize,
    /// Whether the two RAM columns are drawn.
    ram: RamColumns,
}

/// Whether a profile carries memory readings to draw.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RamColumns {
    Shown,
    Absent,
}

impl Columns {
    /// The layout that fits every label in `labels`.
    fn fitting(labels: &[String], ram: RamColumns) -> Self {
        let longest = labels.iter().map(|l| l.chars().count()).max().unwrap_or(0);
        Self {
            label: LABEL_COL_MIN.max(longest + LABEL_GUTTER),
            ram,
        }
    }

    /// One row: the label padded to its column, then the time. Padding counts
    /// display chars, and a box-drawing glyph is one.
    fn timed(&self, label: &str, time: &str) -> String {
        let pad = self.label.saturating_sub(label.chars().count());
        format!("{label}{:pad$}{time:>VALUE_COL$}", "")
    }

    /// [`timed`](Self::timed) with the RAM columns, when the profile has them.
    fn row(&self, label: &str, time: &str, delta: &str, rss: &str) -> String {
        let mut row = self.timed(label, time);
        if self.ram == RamColumns::Shown {
            row.push_str(&format!("  {delta:>VALUE_COL$}  {rss:>VALUE_COL$}"));
        }
        row
    }
}

/// Print the recorded samples as a box-drawing time + RAM tree to
/// stderr. No-op when the profiler is disabled or recorded nothing.
pub(crate) fn render(prof: &Profiler) {
    let mut samples = prof.samples();
    if samples.is_empty() {
        return;
    }
    // Samples are recorded on completion (post-order); sort by entry
    // order so each group prints before the children nested under it.
    samples.sort_by_key(|s| s.start_seq);
    let ram = match samples.iter().any(|s| s.rss_after != 0) {
        true => RamColumns::Shown,
        false => RamColumns::Absent,
    };
    let last = last_in_level(&samples);
    let labels: Vec<String> = (0..samples.len())
        .map(|i| format!("{}{}", branch_prefix(&samples, &last, i), samples[i].name))
        .collect();
    let columns = Columns::fitting(&labels, ram);

    let title = match ram {
        RamColumns::Shown => "compile time + RAM per pass (Δ working set / RSS after)",
        RamColumns::Absent => "compile time per pass",
    };
    eprintln!("[axle] {title}");
    eprintln!("{}", columns.row("pass", "time", "Δram", "rss"));

    for (label, s) in labels.iter().zip(&samples) {
        let row = columns.row(
            label,
            &fmt_dur(s.dur),
            &fmt_delta(s.rss_delta),
            &fmt_bytes(s.rss_after),
        );
        eprintln!("{row}");
    }

    // Wall-clock total of the top-level phases (depth 0) so the sum
    // isn't double-counted with the nested sub-passes.
    let total: Duration = samples.iter().filter(|s| s.depth == 0).map(|s| s.dur).sum();
    eprintln!("{}", columns.timed("total", &fmt_dur(total)));
}

/// `last[i]` = the sample at index `i` is the final child at its depth
/// within its parent (no later sibling before the level closes). Drives
/// the `└─` vs `├─` connector and whether an ancestor draws `│`.
fn last_in_level(samples: &[PassSample]) -> Vec<bool> {
    (0..samples.len())
        .map(|i| {
            let d = samples[i].depth;
            samples[i + 1..]
                .iter()
                .take_while(|s| s.depth >= d)
                .all(|s| s.depth > d)
        })
        .collect()
}

/// Build the `│  `/`   ` ancestor columns + the `├─ `/`└─ ` connector
/// for the sample at `i`.
fn branch_prefix(samples: &[PassSample], last: &[bool], i: usize) -> String {
    let depth = samples[i].depth as usize;
    let mut prefix = String::new();
    // Ancestor columns: a vertical bar when that ancestor still has a
    // later sibling, blank when it was the last of its level.
    for level in 0..depth {
        let anc = ancestor_at(samples, i, level as u8);
        prefix.push_str(if anc.is_some_and(|a| last[a]) {
            "    "
        } else {
            "│   "
        });
    }
    prefix.push_str(if last[i] { "└── " } else { "├── " });
    prefix
}

/// Index of `i`'s ancestor at `level` — the nearest preceding sample of
/// that depth.
fn ancestor_at(samples: &[PassSample], i: usize, level: u8) -> Option<usize> {
    samples[..i].iter().rposition(|s| s.depth == level)
}

/// `1.23ms` / `12.5µs` / `2.1s` — a compact fixed-ish duration.
fn fmt_dur(d: Duration) -> String {
    let ns = d.as_nanos();
    if ns >= 1_000_000_000 {
        format!("{:.2}s", d.as_secs_f64())
    } else if ns >= 1_000_000 {
        format!("{:.2}ms", ns as f64 / 1_000_000.0)
    } else if ns >= 1_000 {
        format!("{:.1}µs", ns as f64 / 1_000.0)
    } else {
        format!("{ns}ns")
    }
}

/// Absolute byte count as MB (`14.4 MB`), or `—` when unmeasured.
fn fmt_bytes(b: u64) -> String {
    if b == 0 {
        "—".to_string()
    } else {
        format!("{:.1} MB", b as f64 / (1024.0 * 1024.0))
    }
}

/// Signed working-set delta as MB (`+2.1 MB` / `-0.4 MB`), `0` shown
/// as a dash so the eye catches the passes that actually moved memory.
fn fmt_delta(delta: i64) -> String {
    if delta == 0 {
        "—".to_string()
    } else {
        format!("{:+.1} MB", delta as f64 / (1024.0 * 1024.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHORT_LABEL: &str = "├── lex";
    const LONG_LABEL: &str = "│   │   ├── a_pass_whose_name_outgrows_the_narrowest_column";

    fn layout(ram: RamColumns) -> Columns {
        Columns::fitting(&[SHORT_LABEL.to_string(), LONG_LABEL.to_string()], ram)
    }

    #[test]
    fn test_columns_long_label_keeps_every_row_the_same_width() {
        let columns = layout(RamColumns::Shown);
        let short = columns.row(SHORT_LABEL, "7.7µs", "+0.0 MB", "18.6 MB");
        let long = columns.row(LONG_LABEL, "500ns", "—", "29.8 MB");
        let header = columns.row("pass", "time", "Δram", "rss");

        assert_eq!(short.chars().count(), long.chars().count());
        assert_eq!(header.chars().count(), long.chars().count());
    }

    #[test]
    fn test_columns_long_label_is_separated_from_its_time() {
        let columns = layout(RamColumns::Absent);
        let long = columns.timed(LONG_LABEL, "12.34ms");

        assert!(long.contains(&format!("{LONG_LABEL}  ")));
    }

    #[test]
    fn test_columns_short_profile_keeps_the_narrowest_width() {
        let columns = Columns::fitting(&[SHORT_LABEL.to_string()], RamColumns::Absent);

        assert_eq!(columns.label, LABEL_COL_MIN);
    }

    #[test]
    fn test_columns_without_ram_draws_the_time_column_alone() {
        let columns = layout(RamColumns::Absent);
        let row = columns.row(SHORT_LABEL, "7.7µs", "+0.0 MB", "18.6 MB");

        assert!(!row.contains("MB"));
    }
}
