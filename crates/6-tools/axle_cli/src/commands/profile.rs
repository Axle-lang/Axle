//! `axle profile` — build a program, run it, and say where its time went.
//!
//! Entry: a [`ProfileRequest`] from the dispatch. Exit: a report on stdout and,
//! when a sampler ran, a flamegraph beside it.
//!
//! # What this command promises
//!
//! **It always returns.** A program with a main loop is ended by the deadline
//! or by Ctrl-C, and either way the report is written for what was measured.
//! Profiling a game by playing it for twenty seconds and pressing Ctrl-C is
//! the normal way to use this, not a failure of it.
//!
//! **It always reports something.** The two samplers each need a permission
//! the machine may withhold — `perf_event_paranoid` on Linux, an elevated ETW
//! session on Windows. When one is refused the run still happens and still
//! reports wall clock, CPU split and peak resident set, with one line saying
//! what to do about the missing half.

use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, fs, process};

use colored::*;

use axle_common::abi::{crate_symbol, runtime_symbol, stdlib_symbol};

use axle_bench::profile::flamegraph;
use axle_bench::{Ended, Sampler};
use axle_cli::profile_dump::{self, FunctionTable, Measure, Profile};
use axle_cli::profile_map::{self, MappedFn};
use axle_cli::project;
use axle_project::Manifest;

/// Everything the dispatch resolved for one profiling run.
///
/// A struct rather than eight positional arguments: half of them are numbers,
/// and `(frequency, timeout, top)` is three `u*` in a row that nothing would
/// report the swapping of (CONV-014).
pub(crate) struct ProfileRequest {
    pub input: PathBuf,
    pub opt_level: u8,
    pub frequency: u32,
    pub output: Option<PathBuf>,
    pub timeout: u64,
    pub top: usize,
    pub features: Vec<String>,
    pub args: Vec<String>,
    /// Ask the OS to sample instead of instrumenting the build.
    pub sample: bool,
}

pub(crate) fn profile_command(req: ProfileRequest) -> Result<(), String> {
    if !req.input.exists() {
        return Err(format!("input not found: {}", req.input.display()));
    }
    let axle_bin =
        env::current_exe().map_err(|e| format!("cannot resolve current axle binary: {}", e))?;
    let svg_path = req
        .output
        .clone()
        .unwrap_or_else(|| default_svg(&req.input));

    println!(
        "{}",
        format!(
            "Profiling {} (-O{}, {} Hz, {} s cap)",
            describe(&req.input),
            req.opt_level,
            req.frequency,
            req.timeout
        )
        .cyan()
    );
    if !req.features.is_empty() {
        // Named beside the build it describes: a profile of a build with the
        // wrong features on is a profile of a different program.
        println!("  features: {}", req.features.join(", "));
    }
    println!(
        "  {}",
        "press Ctrl-C to stop early and keep the samples".dimmed()
    );

    let dump = env::temp_dir().join(format!("axle-profile-{}.txt", process::id()));
    let spec = axle_bench::ProfileSpec {
        input: req.input.as_path(),
        axle_bin: axle_bin.as_path(),
        opt_level: req.opt_level,
        features: &req.features,
        frequency: req.frequency,
        output_svg: svg_path.as_path(),
        timeout: Duration::from_secs(req.timeout),
        program_args: &req.args,
        top: req.top,
        instrument: !req.sample,
        dump_path: dump.as_path(),
    };
    let report = axle_bench::profile_program(spec).map_err(|e| format!("{}", e))?;
    print_report(&report);
    if !req.sample {
        print_call_tree(&report, &svg_path, req.top);
    }
    let _ = fs::remove_file(&dump);
    Ok(())
}

/// The input as a line of the report names it.
///
/// `readable` folds `.` away to the empty string, which is right for a path
/// inside a message and wrong as the whole subject of one — the opening line
/// read `Profiling  (-O1, …)`. A directory falls back to its own name, which
/// is what the user calls the project.
fn describe(input: &Path) -> String {
    let readable = project::readable(input);
    if !readable.is_empty() {
        return readable;
    }
    project_name(input).unwrap_or_else(|| ".".to_string())
}

/// What to call the project rooted at `dir`.
///
/// The manifest's `[package] name` first, and the directory's own name only
/// when there is no manifest to ask. They usually agree; when they do not, the
/// package name is the one the author chose and the one `axle build` already
/// names the artefact after — a report that called it something else would be
/// naming a third thing.
fn project_name(dir: &Path) -> Option<String> {
    if let Ok(manifest) = Manifest::load(dir) {
        return Some(manifest.package.name);
    }
    dir.canonicalize()
        .ok()?
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
}

/// Where the SVG goes when the user named nothing.
///
/// The input's file stem for a file, and the directory's own name for a
/// project — `voxel.svg` rather than `..svg`, which is what a stem gives for
/// `.`.
fn default_svg(input: &Path) -> PathBuf {
    let name = if input.is_dir() {
        project_name(input)
    } else {
        input.file_stem().map(|s| s.to_string_lossy().into_owned())
    };
    PathBuf::from(format!("{}.svg", name.unwrap_or_else(|| "profile".into())))
}

/// Column the hot list's numbers end at, shared by its header and its rows so
/// the two cannot drift apart.
const SAMPLE_COL: usize = 12;

fn print_report(report: &axle_bench::ProfileReport) {
    println!();
    println!("{}", "  run".bold());
    println!("    {:<14}{}", "ended", ended_text(report));
    println!("    {:<14}{}", "wall", fmt_ms(Some(report.elapsed_ms)));
    println!(
        "    {:<14}{}  user  {}  system",
        "cpu",
        fmt_ms(report.user_ms),
        fmt_ms(report.system_ms)
    );
    println!("    {:<14}{}", "peak rss", fmt_kb(report.max_rss_kb));

    match &report.sampler {
        // An instrumented run has no sampler section: the call tree below is
        // the whole answer, and a line about samples would describe a
        // mechanism that did not run.
        _ if report.dump_path.is_some() => {}
        Sampler::Unavailable(why) => {
            println!();
            println!("  {} {}", "no samples:".yellow().bold(), why);
        }
        Sampler::Used(_) if report.hot.is_empty() => {
            println!();
            println!(
                "  {} the run was too short to sample — raise --timeout, or give the \
                 program work to do",
                "no samples:".yellow().bold()
            );
        }
        Sampler::Used(backend) => {
            println!();
            println!(
                "{}",
                format!(
                    "  hot functions ({} samples, {})",
                    report.samples_collected, backend
                )
                .bold()
            );
            println!(
                "    {:>SAMPLE_COL$} {:>7}  {}",
                "samples".dimmed(),
                "self".dimmed(),
                "function".dimmed()
            );
            for f in &report.hot {
                println!(
                    "    {:>SAMPLE_COL$} {:>6.1}%  {}",
                    f.self_samples,
                    f.percent,
                    pretty_symbol(&f.name)
                );
            }
            if let Some(svg) = &report.svg_path {
                println!();
                println!("{}", format!("  ✓ flamegraph → {}", svg).green());
            }
            if report.hot.iter().any(|f| f.name == "main") {
                // Said rather than left for the reader to wonder about: at
                // -O2 and above most of a program's functions have been
                // folded into their callers, and the samples that landed in
                // them are attributed to whatever survived.
                println!(
                    "    {}",
                    "note: at -O2 and above, inlined functions are attributed to their \
                     caller — profile at -O1 to see the call structure"
                        .dimmed()
                );
            }
        }
    }
    println!();
}

fn ended_text(report: &axle_bench::ProfileReport) -> String {
    match report.ended {
        Ended::Exited => match report.exit_code {
            Some(0) | None => "the program exited".to_string(),
            Some(code) => format!("the program exited with code {code}"),
        },
        Ended::TimedOut => "stopped at the --timeout cap".to_string(),
        Ended::Interrupted => "stopped by Ctrl-C".to_string(),
    }
}

/// A duration, in the unit a reader can hold: seconds past a second,
/// milliseconds below it.
fn fmt_ms(ms: Option<f64>) -> String {
    match ms {
        None => "—".to_string(),
        Some(ms) if ms >= 1000.0 => format!("{:.2} s", ms / 1000.0),
        Some(ms) => format!("{:.0} ms", ms),
    }
}

/// A size, in the unit a reader can hold.
fn fmt_kb(kb: Option<u64>) -> String {
    match kb {
        None => "—".to_string(),
        Some(kb) if kb >= 1024 * 1024 => format!("{:.2} GiB", kb as f64 / (1024.0 * 1024.0)),
        Some(kb) if kb >= 1024 => format!("{:.1} MiB", kb as f64 / 1024.0),
        Some(kb) => format!("{kb} KiB"),
    }
}

/// A symbol as a reader wants it: the compiler's own prefixes dropped.
///
/// Done here and not in `axle_bench`, which carries no Axle dependency by
/// design — the prefixes are `axle_common::abi`'s, and this is the side that
/// already knows them.
fn pretty_symbol(sym: &str) -> String {
    for prefix in [
        stdlib_symbol::PREFIX,
        crate_symbol::PREFIX,
        runtime_symbol::PREFIX,
    ] {
        if let Some(rest) = sym.strip_prefix(prefix) {
            return rest.to_string();
        }
    }
    sym.to_string()
}

/// The call tree an instrumented run left: two flamegraphs and two lists.
///
/// Both readings come off the same tree, which is why they can be compared: a
/// frame that is wide in time and narrow in memory, or the reverse, is the
/// question worth asking, and it can only be asked when the two agree about
/// what a frame is.
fn print_call_tree(report: &axle_bench::ProfileReport, svg: &Path, top: usize) {
    use axle_cli::profile_dump::{self, Measure};

    let Some(dump) = report.dump_path.as_ref() else {
        return;
    };
    let Some(profile) = profile_dump::read(Path::new(dump)) else {
        println!(
            "  {} the program did not reach an instrumented function — nothing was recorded",
            "no call tree:".yellow().bold()
        );
        println!();
        return;
    };
    // The table the build wrote beside the binary. Without it every frame is
    // an id, which is still a shape but not an answer.
    let entries = report
        .binary_path
        .as_ref()
        .and_then(|bin| profile_dump_table(Path::new(bin)))
        .unwrap_or_default();
    let table = FunctionTable::new(&entries);

    if profile.paths.is_empty() {
        println!(
            "  {} the run recorded no call path — the program stopped before any \
             instrumented function returned",
            "no call tree:".yellow().bold()
        );
        println!();
        return;
    }

    let cpu = profile_dump::top(&profile, &table, Measure::SelfTime, top);
    if !cpu.is_empty() {
        println!("{}", "  where the time went".bold());
        println!(
            "    {:>10} {:>7} {:>12}  {}",
            "self".dimmed(),
            "share".dimmed(),
            "calls".dimmed(),
            "function".dimmed()
        );
        let total = profile.total_ns().max(1);
        for row in &cpu {
            println!(
                "    {:>10} {:>6.1}% {:>12}  {}  {}",
                fmt_ns(row.value),
                row.value as f64 * 100.0 / total as f64,
                row.calls,
                row.name,
                row.site.dimmed()
            );
        }
        println!();
    }

    // Ordered by the high-water mark, not by what survived: a site that
    // allocates and frees in a loop ends at zero live yet still sets the
    // footprint. `still held` is printed beside it — a site whose peak *is*
    // what it holds is a leak, and the two numbers say so.
    let ram = profile_dump::top(&profile, &table, Measure::PeakLive, top);
    if !ram.is_empty() {
        println!(
            "{}",
            format!(
                "  where the memory went ({} still held at exit, {} ever asked for)",
                fmt_bytes(profile.total_live()),
                fmt_bytes(profile.total_alloc())
            )
            .bold()
        );
        println!(
            "    {:>10} {:>11} {:>10}  {}",
            "peak".dimmed(),
            "still held".dimmed(),
            "allocs".dimmed(),
            "function".dimmed()
        );
        for row in &ram {
            println!(
                "    {:>10} {:>11} {:>10}  {}  {}",
                fmt_bytes(row.value),
                fmt_bytes(row.live_bytes),
                row.calls,
                row.name,
                row.site.dimmed()
            );
        }
        println!();
    }

    render_graph(&profile, &table, Measure::SelfTime, svg, "cpu");
    render_graph(&profile, &table, Measure::PeakLive, svg, "ram");
    println!();
}

/// Read the function table written beside `binary`.
fn profile_dump_table(binary: &Path) -> Option<Vec<Option<MappedFn>>> {
    profile_map::read(&binary.with_extension(profile_map::MAP_EXTENSION))
}

/// Fold one reading of the tree and write it as `<stem>.<kind>.svg`.
fn render_graph(
    profile: &Profile,
    table: &FunctionTable<'_>,
    measure: Measure,
    svg: &Path,
    kind: &str,
) {
    let folded = profile_dump::fold(profile, table, measure);
    if folded.is_empty() {
        return;
    }
    let stem = svg.file_stem().map(|s| s.to_string_lossy().into_owned());
    let out = svg.with_file_name(format!(
        "{}.{kind}.svg",
        stem.unwrap_or_else(|| "profile".into())
    ));
    match flamegraph::render_svg(&folded, &out) {
        Ok(()) => println!(
            "{}",
            format!("  ✓ {kind} flamegraph → {}", out.display()).green()
        ),
        Err(e) => println!("  {} {kind} flamegraph: {e}", "skipped".yellow()),
    }
}

/// Nanoseconds in the unit a reader can hold.
fn fmt_ns(ns: u64) -> String {
    if ns >= 1_000_000_000 {
        format!("{:.2} s", ns as f64 / 1e9)
    } else if ns >= 1_000_000 {
        format!("{:.0} ms", ns as f64 / 1e6)
    } else if ns >= 1_000 {
        format!("{:.0} µs", ns as f64 / 1e3)
    } else {
        format!("{ns} ns")
    }
}

/// Bytes in the unit a reader can hold.
fn fmt_bytes(bytes: u64) -> String {
    const MIB: u64 = 1024 * 1024;
    if bytes >= 1024 * MIB {
        format!("{:.2} GiB", bytes as f64 / (1024.0 * MIB as f64))
    } else if bytes >= MIB {
        format!("{:.1} MiB", bytes as f64 / MIB as f64)
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::{fmt_kb, fmt_ms, pretty_symbol};

    #[test]
    fn test_fmt_ms_changes_unit_at_a_second() {
        assert_eq!(fmt_ms(Some(940.0)), "940 ms");
        assert_eq!(fmt_ms(Some(1500.0)), "1.50 s");
        assert_eq!(fmt_ms(None), "—");
    }

    #[test]
    fn test_fmt_kb_changes_unit_at_each_step() {
        assert_eq!(fmt_kb(Some(512)), "512 KiB");
        assert_eq!(fmt_kb(Some(2048)), "2.0 MiB");
        assert_eq!(fmt_kb(Some(3 * 1024 * 1024)), "3.00 GiB");
        assert_eq!(fmt_kb(None), "—");
    }

    #[test]
    fn test_pretty_symbol_drops_a_compiler_prefix_and_nothing_else() {
        assert_eq!(
            pretty_symbol("__axle_stdlib_text___txtFormatDecimal"),
            "text___txtFormatDecimal"
        );
        assert_eq!(pretty_symbol("main"), "main");
        assert_eq!(pretty_symbol("Grid.churn"), "Grid.churn");
    }
}
