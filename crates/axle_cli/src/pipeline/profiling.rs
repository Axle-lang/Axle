//! `--verbose` / `--timings` driver glue for the cross-crate
//! [`Profiler`](axle_common::Profiler).
//!
//! L4 owns the two things L1's profiler deliberately doesn't: the OS
//! RSS probe ([`current_rss_bytes`], injected so sema/codegen stay
//! OS-agnostic) and the stderr rendering ([`render`]). Sema and codegen
//! only record samples into the profiler this module builds.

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

/// Width of the (tree + label) column, in display chars, before the
/// time/RAM columns begin.
const LABEL_COL: usize = 34;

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
    let with_ram = samples.iter().any(|s| s.rss_after != 0);
    let last = last_in_level(&samples);

    // Header row, column-aligned with the body.
    let mut header = format!("{:<LABEL_COL$}{:>10}", "pass", "time");
    if with_ram {
        header.push_str(&format!("  {:>10}  {:>10}", "Δram", "rss"));
    }
    let title = if with_ram {
        "compile time + RAM per pass (Δ working set / RSS after)"
    } else {
        "compile time per pass"
    };
    eprintln!("[axle] {title}");
    eprintln!("{header}");

    for (i, s) in samples.iter().enumerate() {
        eprintln!("{}", format_row(&samples, &last, i, s, with_ram));
    }

    // Wall-clock total of the top-level phases (depth 0) so the sum
    // isn't double-counted with the nested sub-passes.
    let total: std::time::Duration = samples.iter().filter(|s| s.depth == 0).map(|s| s.dur).sum();
    eprintln!("{:<LABEL_COL$}{:>10}", "total", fmt_dur(total));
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

/// One tree row: `<branch prefix><label>  <time>  <Δram>  <rss>`.
fn format_row(
    samples: &[PassSample],
    last: &[bool],
    i: usize,
    s: &PassSample,
    with_ram: bool,
) -> String {
    let label = if s.name.is_empty() { s.group } else { s.name };
    let tree = format!("{}{label}", branch_prefix(samples, last, i));
    // Pad on display-char count; box-drawing glyphs are width 1 each.
    let pad = LABEL_COL.saturating_sub(tree.chars().count());
    let mut row = format!("{tree}{:pad$}{:>10}", "", fmt_dur(s.dur));
    if with_ram {
        row.push_str(&format!(
            "  {:>10}  {:>10}",
            fmt_delta(s.rss_delta),
            fmt_bytes(s.rss_after)
        ));
    }
    row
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
fn fmt_dur(d: std::time::Duration) -> String {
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
